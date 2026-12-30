use crate::dao::client_dao::Client;
use crate::nps;
use crate::nps::nps_proxy::tcp_proxy;
use crate::nps::ClientLive;
use crate::nps_error::NpsError;
use lib_np_common::crypto::{CipherReader, CipherWriter, Master};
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

// 保持客户端连接
// - master 本次会话的主密钥
pub async fn hold_on(client: Client, master: Master, reader: MainReader, writer: MainWriter) -> Result<(), NpsError> {
    let client_id = client.id;

    // 先尝试关闭之前的连接
    shutdown(client_id).await?;

    //用来记录最后一次心跳时间
    let heart_time = Arc::new(AtomicU64::new(time_util::current_millis()));
    let (sender, receiver) = tokio::sync::mpsc::channel::<Vec<u8>>(1024);
    let closer = Arc::new(Notify::new());
    nps::CLIENT_LIVE_MAP.lock().await.insert(
        client_id,
        ClientLive {
            tcp_pool: Vec::new(),
            tcp_pool_notify: Arc::new(Notify::new()),
            sender,
            heart_time: heart_time.clone(),
            closer: closer.clone(),
            master,
            session_id: NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed),
        },
    );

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

/// 开始会话
async fn start(
    client_id: i64,
    mut reader: MainReader,
    mut writer: MainWriter,
    closer: Arc<Notify>,
    heart_time: Arc<AtomicU64>,
    mut receiver: Receiver<Vec<u8>>,
) -> Result<(), NpsError> {

    //将客户端id发送给NPC客户端
    writer.write_all(&client_id.to_be_bytes()).await?;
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
