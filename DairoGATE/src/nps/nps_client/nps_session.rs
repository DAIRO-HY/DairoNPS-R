use crate::dao::client_dao;
use crate::dao::client_dao::Client;
use crate::nps;
use crate::nps::nps_proxy::tcp_proxy;
use crate::nps::ClientLive;
use crate::nps_error::NpsError;
use lib_np_common::crypto::{CipherReader, CipherWriter, InstanceId, Master};
use lib_np_common::{head_flag, time_util};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, ReadHalf, WriteHalf};
use tokio::net::TcpStream;
use tokio::sync::mpsc::Receiver;
use tokio::sync::Notify;
use tokio::time::Duration;
use tokio::{io, select};
//往客户端发送指令的专用连接

/// 主连接解密读取端
pub type MainReader = CipherReader<ReadHalf<TcpStream>>;

/// 主连接加密写入端
pub type MainWriter = CipherWriter<WriteHalf<TcpStream>>;

/// 会话编号生成器,每次登录都不一样,用来判断加入连接池的连接是否属于当前会话
static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(1);

/// 客户端登录信息
pub struct LoginInfo {
    /// 客户端ip地址
    pub ip: String,

    /// 客户端版本号
    pub version: String,

    /// 客户端设备信息
    pub device: String,

    /// 客户端实例ID,客户端进程启动时随机生成,进程不退出就不会变
    pub instance_id: InstanceId,
}

/// 登录登记结果
enum Register {
    /// 登记成功
    Ok,

    /// 该秘钥正在被其他客户端使用
    InUse,
}

// 保持客户端连接
// - master 本次会话的主密钥
pub async fn hold_on(
    client: Client,
    master: Master,
    login: LoginInfo,
    reader: MainReader,
    mut writer: MainWriter,
) -> Result<(), NpsError> {
    let client_id = client.id;

    //用来记录最后一次心跳时间
    let heart_time = Arc::new(AtomicU64::new(time_util::current_millis()));
    let (sender, receiver) = tokio::sync::mpsc::channel::<Vec<u8>>(1024);
    let closer = Arc::new(Notify::new());
    let live = ClientLive {
        tcp_pool: Vec::new(),
        tcp_pool_notify: Arc::new(Notify::new()),
        sender,
        heart_time: heart_time.clone(),
        closer: closer.clone(),
        master,
        session_id: NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed),
        instance_id: login.instance_id,
    };
    if let Register::InUse = register(client_id, live).await {
        //先登录的客户端优先,不能把正在使用的客户端挤掉线(例如远程电脑一旦掉线就无法再操控)
        println!(
            "-->客户端:{}({}) 的秘钥正在被其他客户端使用,拒绝来自 {} 的登录",
            client.name, client_id, login.ip
        );
        writer.write_u8(head_flag::KEY_IN_USE).await?;
        writer.shutdown().await?;
        return Ok(());
    }

    //登录成功之后才记录连接信息,被拒绝的客户端不能覆盖正在使用的客户端的信息
    let _ = client_dao::set_connection_info(
        &mut lib_db::get_context(),
        client_dao::SetConnectionInfoParam {
            id: client_id,
            ip: login.ip,
            client_version: login.version,
            device: login.device,
            last_login_date: time_util::current_millis() as i64,
        },
    )
    .await;

    //开启该客户端下所有隧道监听
    //客户端会话初始化失败时，如果直接抛出异常，会留下一条永远删不掉的记录。并且，之后调用 shutdown(id) 会一直等这条记录被删，永远等不到
    //所以，一但客户端被添加到 CLIENT_LIVE_MAP 中，就不要直接抛出错误
    if let Err(e) = tcp_proxy::ready_client(client_id).await{
        remove_session(client_id).await;
        return Err(e);
    }
    let rs = start(client_id, reader, writer, closer, heart_time, receiver).await;

    //会话结束后,移除会话
    remove_session(client_id).await;
    rs
}

/// 登记客户端会话
/// - 该秘钥当前没有在线: 登记成功
/// - 在线,并且是同一个客户端实例(例如网络切换后重连): 关闭旧会话后登记
/// - 在线,但是是其他客户端实例: 拒绝
/// 检查和登记必须在同一把锁内完成,否则两个客户端同时登录时,后登录的仍然会把先登录的挤掉
async fn register(client_id: i64, live: ClientLive) -> Register {
    loop {
        let mut client_map = nps::CLIENT_LIVE_MAP.lock().await;
        match client_map.get(&client_id) {
            None => {
                client_map.insert(client_id, live);
                return Register::Ok;
            }
            Some(old) if old.instance_id != live.instance_id => return Register::InUse,
            Some(old) => {
                //同一个客户端实例重连,旧会话已经失效,关闭旧会话
                //必须等旧会话从CLIENT_LIVE_MAP中移除之后再登记,否则旧会话结束时会把新会话一起移除
                old.closer.notify_waiters();
                drop(client_map);
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    }
}

/// 开始会话
async fn start(
    client_id: i64,
    mut reader: MainReader,
    mut writer: MainWriter,
    closer: Arc<Notify>,
    heart_time: Arc<AtomicU64>,
    mut receiver: Receiver<Vec<u8>>,
) -> Result<(), NpsError> {

    //发送登录成功标记及客户端id
    let mut data = Vec::with_capacity(1 + 8);
    data.push(head_flag::CONNECT_SUCCESS);
    data.extend_from_slice(&client_id.to_be_bytes());
    writer.write_all(&data).await?;
    let notified = closer.notified();
    tokio::pin!(notified);
    loop {
        select! {
            _ = &mut notified => {
                // println!("-->收到关闭客户端通知");
                break;
            }
            recv_result = receiver.recv() => {
                let Some(data) = recv_result else {

                    //对方可能已经关闭，直接结束
                    return Err(NpsError::SendDataError);
                };
                writer.write_all(&data).await?;
            }
            flag = reader.read_u8() =>{//从npc客户端读取标记(解密只发生在读到数据时,所以可以放在select!里)
                let flag = flag?;
                if flag != head_flag::MAIN_HEART_BEAT {
                    return Err(NpsError::UnknowFlagError(flag));
                }
                writer.write_u8(head_flag::MAIN_HEART_BEAT).await?;

                //记录当前心跳时间
                heart_time.store(time_util::current_millis(), Ordering::Relaxed);
            }
        }
    }
    Ok(())
}

/**
 * 向客户端申请TCP连接池请求
 * @param clientId 客户端ID
 * @param count 申请数量
 */
pub async fn send_tcp_pool_request(client_id: i64, count: u8) {
    let tx = {
        if let Some(client_live) = nps::CLIENT_LIVE_MAP.lock().await.get(&client_id) {
            client_live.sender.clone()
        } else {
            return;
        }
    };
    tx.send(vec![head_flag::REQUEST_TCP_POOL, count])
        .await
        .unwrap_or_else(|it| println!("-->往客户端发送数据失败:{:?}", it));
}

// 关闭客户端
async fn remove_session(client_id: i64) {
    //移除连接
    nps::CLIENT_LIVE_MAP.lock().await.remove(&client_id);

    //获取当前客户端下的所有隧道关闭监听器
    let channel_ids: Vec<Arc<Notify>> = nps::CHANNEL_LIVE_MAP
        .lock()
        .await
        .iter()
        .filter(|(channel_id, channel_live)| channel_live.client_id == client_id)
        .map(|(channel_id, channel_live)| channel_live.closer.clone())
        .collect();

    // 关闭正在监听的隧道
    channel_ids.iter().for_each(|it| it.notify_waiters());
}

// 关闭一个客户端
pub async fn shutdown(client_id: i64) -> io::Result<()> {
    loop {
        let client_map = nps::CLIENT_LIVE_MAP.lock().await;
        if let Some(client_live) = client_map.get(&client_id) {
            client_live.closer.notify_waiters();
            drop(client_map);

            //这里很快就会被关闭，所以不需要设置过长的等待时间
            // println!("-->等待旧连接关闭...");
            tokio::time::sleep(Duration::from_millis(10)).await;
            continue;
        }
        break;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_live(instance: u8) -> ClientLive {
        let (sender, _receiver) = tokio::sync::mpsc::channel::<Vec<u8>>(1);
        ClientLive {
            tcp_pool: Vec::new(),
            tcp_pool_notify: Arc::new(Notify::new()),
            sender,
            heart_time: Arc::new(AtomicU64::new(0)),
            closer: Arc::new(Notify::new()),
            master: [0u8; 32],
            session_id: NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed),
            instance_id: [instance; 16],
        }
    }

    /// 模拟一个在线的旧会话:收到关闭通知后才从CLIENT_LIVE_MAP中移除
    async fn spawn_old_session(client_id: i64, instance: u8) -> Arc<Notify> {
        let live = new_live(instance);
        let closer = live.closer.clone();
        nps::CLIENT_LIVE_MAP.lock().await.insert(client_id, live);
        let notified = closer.clone();
        tokio::spawn(async move {
            notified.notified().await;
            nps::CLIENT_LIVE_MAP.lock().await.remove(&client_id);
        });
        closer
    }

    #[tokio::test]
    async fn first_login_wins_same_instance_replaces() {
        //没有在线时直接登记
        assert!(matches!(register(-1, new_live(1)).await, Register::Ok));
        nps::CLIENT_LIVE_MAP.lock().await.remove(&-1);

        //其他实例正在使用: 拒绝,并且旧会话不受影响
        spawn_old_session(-2, 1).await;
        assert!(matches!(register(-2, new_live(2)).await, Register::InUse));
        assert_eq!(nps::CLIENT_LIVE_MAP.lock().await.get(&-2).unwrap().instance_id, [1u8; 16]);

        //同一个实例重连: 关闭旧会话后登记新会话
        let new = new_live(1);
        let new_session_id = new.session_id;
        let rs = tokio::time::timeout(Duration::from_secs(2), register(-2, new)).await;
        assert!(matches!(rs, Ok(Register::Ok)));
        assert_eq!(nps::CLIENT_LIVE_MAP.lock().await.get(&-2).unwrap().session_id, new_session_id);
    }
}
