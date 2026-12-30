use crate::application::Argument;
use crate::npc_error::NpcError;
use crate::{application, tcp_pool};
use lib_np_common::crypto::{self, CipherReader, CipherWriter, Master};
use lib_np_common::{head_flag, time_util};
use std::io::ErrorKind;
use std::sync::atomic::Ordering;
use tokio::io::{AsyncReadExt, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::net::TcpStream;
use tokio::time::Duration;
use tokio::time::sleep;
use tokio::{io, select, try_join};

/// 主连接解密读取端
type MainReader = CipherReader<ReadHalf<TcpStream>>;

/// 主连接加密写入端
type MainWriter = CipherWriter<WriteHalf<TcpStream>>;

/// 标记为已开启状态,检查和设置在同一把锁内完成,防止并发调用时重复开启
/// 返回false表示已经在运行中
pub(crate) fn try_open() -> bool {
    let mut is_opened = application::IS_OPENED.lock().unwrap();
    if *is_opened {
        return false;
    }
    *is_opened = true;
    true
}

/// 开启客户端,调用前必须先通过try_open()标记为已开启状态
pub(crate) async fn open(args: Argument) {
    println!("-->NPC服务开启成功");
    *application::NPC_CONNECT_MSG.lock().unwrap() = "正在连接NPS服务器...".to_string();
    check_heart(args).await;

    //心跳检测已经退出,不会再创建新的连接,这时再关闭所有连接,防止stop之后还有连接在运行
    shutdown_all().await;

    //重置心跳时间,方便下次能快速连接
    application::LAST_HEART_TIME.store(0, Ordering::Relaxed);
    *application::IS_OPENED.lock().unwrap() = false;
}

pub async fn stop() {
    if !*application::IS_OPENED.lock().unwrap() {
        //如果没有运行中
        return;
    }

    //通知心跳检测退出,open()退出前会关闭当前会话,所以IS_OPENED变为false时会话已经关闭
    while *application::IS_OPENED.lock().unwrap() {
        println!("-->正在停止服务...");
        application::APP_CLOSER.notify_waiters();
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

// 检测心跳
async fn check_heart(args: Argument) {
    let app_closer = &application::APP_CLOSER;
    loop {
        select! {
            _ = app_closer.notified() => {
                // println!("收到关闭通知，准备关闭应用...");
                // 这里可以执行一些清理操作，例如关闭连接、释放资源等
                break;
            }

            _ = async{
                //使用saturating_sub,防止系统时间被往回调时相减溢出
                if time_util::current_millis()
                    .saturating_sub(application::LAST_HEART_TIME.load(Ordering::Relaxed))
                    > application::CHECK_HEART_TIME
                {

                    //长时间没有收到心跳，视为掉线
                    create_connection(args.clone()).await;
                }
                tokio::time::sleep(Duration::from_millis(application::CHECK_HEART_TIME)).await;
            } => {

            }
        }
    }
}

// 创建连接
async fn create_connection(args: Argument) {
    //关闭上次会话,application::NPC_CLOSER会重新进入等待状态
    shutdown_npc().await;
    *application::NPC_CONNECT_MSG.lock().unwrap() = "正在连接NPS服务器...".to_string();

    // 与服务端建立连接
    let nps_tcp = match TcpStream::connect(format!("{}:{}", args.host, args.tcp_port)).await {
        Ok(v) => v,
        Err(e) => {
            println!(
                "-->与主机连接失败:{}:{}  error:{:?}",
                args.host, args.tcp_port, e
            );
            *application::NPC_CONNECT_MSG.lock().unwrap() = format!(
                "与主机连接失败:{}:{}  错误:{:?}",
                args.host, args.tcp_port, e
            );
            return;
        }
    };
    //关闭Nagle算法,小数据包立即发送,否则交互频繁的应用(SSH、数据库等)可能被延迟确认卡住几十毫秒
    let _ = nps_tcp.set_nodelay(true);

    //必须在spawn之前标记为运行中,否则spawn的任务还没开始执行时,shutdown_npc会认为没有会话在运行
    *application::IS_NPC_RUNNING.lock().unwrap() = true;
    tokio::spawn(async move {
        spawn_start(args, nps_tcp).await;
        *application::IS_NPC_RUNNING.lock().unwrap() = false;

        println!("-->与服务端连接已经断开");
    });
}

async fn spawn_start(args: Argument, nps_tcp: TcpStream) {
    let closer = &application::NPC_CLOSER;
    select! {
        _ = closer.notified() => {
            // println!("收到关闭通知，准备关闭连接...");
            return;
        }
        result = start(args, nps_tcp) =>{
            match result {
                Err(NpcError::IoError(e)) if e.kind() == ErrorKind::UnexpectedEof =>{

                    //正常关闭
                    // println!("-->与服务端连接已经断开");
                }
                Err(e) =>{
                    println!("-->与主机通信发生了错误:{:?}", e);
                }
                _=>{}
            }
        }
    }
}

/// 当前会话信息,创建连接池时使用,避免重新登录后新旧会话混用
#[derive(Clone, Copy)]
pub(crate) struct Session {
    pub client_id: i64,

    /// 本次会话的主密钥
    pub master: Master,
}

/**
 * 开始
 * 登录握手(双方都要证明自己持有秘钥,秘钥本身不在网络上传输):
 *   C → S  CLIENT_TO_SERVER_MAIN_CONNECTION key_id(16) nonce_c(16)
 *   S → C  UNKNOW_KEY | DISABLED_KEY | CONNECT_SUCCESS nonce_s(16) server_proof(32)
 *   C → S  client_proof(32)
 *   之后主连接两个方向全部加密
 */
async fn start(args: Argument, mut nps_tcp: TcpStream) -> Result<(), NpcError> {
    //向服务器端发送客户端标识及随机数
    let key_id = crypto::key_id(&args.key);
    let nonce_c = crypto::random_nonce();
    let mut hello = Vec::with_capacity(1 + crypto::KEY_ID_LEN + crypto::NONCE_LEN);
    hello.push(head_flag::CLIENT_TO_SERVER_MAIN_CONNECTION);
    hello.extend_from_slice(&key_id);
    hello.extend_from_slice(&nonce_c);
    nps_tcp.write_all(&hello).await?;

    let flag = nps_tcp.read_u8().await?;
    match flag {
        head_flag::UNKNOW_KEY => {
            //未知的秘钥,直接返回,不再进行后续操作
            println!("-->未知的秘钥:{}", args.masked_key());
            *application::NPC_CONNECT_MSG.lock().unwrap() = "未知的秘钥".to_string();
            return Ok(());
        }
        head_flag::DISABLED_KEY => {
            //未知的秘钥,直接返回,不再进行后续操作
            println!("-->该秘钥被禁用:{}", args.masked_key());
            *application::NPC_CONNECT_MSG.lock().unwrap() = "该秘钥被禁用".to_string();
            return Ok(());
        }
        head_flag::CONNECT_SUCCESS => {}
        _ => {
            return Err(NpcError::UnknowFlagError(flag));
        }
    }

    //校验服务端的证明,防止连接到伪造的服务端
    let mut nonce_s: crypto::Nonce = [0u8; crypto::NONCE_LEN];
    let mut server_proof: crypto::Tag = [0u8; crypto::TAG_LEN];
    nps_tcp.read_exact(&mut nonce_s).await?;
    nps_tcp.read_exact(&mut server_proof).await?;
    if !crypto::verify_server_proof(&args.key, &key_id, &nonce_c, &nonce_s, &server_proof) {
        println!("-->服务端认证失败");
        *application::NPC_CONNECT_MSG.lock().unwrap() =
            "服务端认证失败,请确认服务端地址及版本是否正确".to_string();
        return Err(NpcError::AuthError);
    }

    //向服务端证明客户端持有秘钥
    let client_proof = crypto::client_proof(&args.key, &key_id, &nonce_c, &nonce_s);
    nps_tcp.write_all(&client_proof).await?;

    //从这里开始,主连接全部加密
    let master = crypto::derive_master(&args.key, &nonce_c, &nonce_s);
    let cipher = crypto::main_cipher(&master);
    let (reader, writer) = io::split(nps_tcp);
    let mut reader = CipherReader::new(reader, cipher.s2c);
    let mut writer = CipherWriter::new(writer, cipher.c2s);

    //发送客户端版本号、实例ID及设备信息
    let version = application::VERSION.as_bytes();
    let device = args.device_info();
    let device = device.as_bytes();
    let mut data = Vec::with_capacity(1 + version.len() + crypto::INSTANCE_ID_LEN + 1 + device.len());
    data.push(version.len() as u8);
    data.extend_from_slice(version);
    data.extend_from_slice(&*application::INSTANCE_ID);
    data.push(device.len() as u8);
    data.extend_from_slice(device);
    writer.write_all(&data).await?;

    let flag = reader.read_u8().await?;
    match flag {
        head_flag::KEY_IN_USE => {
            //先登录的客户端优先,这里不能挤掉对方,等对方离线之后,心跳检测会自动重新连接
            println!("-->该秘钥正在被其他客户端使用:{}", args.masked_key());
            *application::NPC_CONNECT_MSG.lock().unwrap() =
                "该秘钥正在被其他客户端使用,等待对方离线后自动连接".to_string();
            return Ok(());
        }
        head_flag::CONNECT_SUCCESS => {}
        _ => {
            return Err(NpcError::UnknowFlagError(flag));
        }
    }

    //获取客户端ID
    let client_id = reader.read_i64().await?;
    application::CLIENT_ID.store(client_id, Ordering::Relaxed);
    let session = Session { client_id, master };

    *application::NPC_CONNECT_MSG.lock().unwrap() = "已连接到NPS服务器".to_string();
    println!("-->与服务端连接成功");
    let result = try_join!(heart(&mut writer), receive(args, session, reader));

    if let Err(e) = result {
        return Err(e);
    }
    Ok(())
}

/**
 * 从服务端收到数据
 */
async fn receive(args: Argument, session: Session, mut reader: MainReader) -> Result<(), NpcError> {
    loop {
        let flag = reader.read_u8().await?;
        //fmt.Printf("-->收到标记：%d : %c\n", flag, rune(flag))
        match flag {
            //服务器向客户端申请TCP连接池请求
            head_flag::REQUEST_TCP_POOL => {
                let count = reader.read_u8().await?;
                tcp_pool::create(args.clone(), session, count)
            }

            // //服务器向客户端申请UDP连接池请求
            // case HeaderUtil.REQUEST_UDP_POOL:
            // 	header, err := HeaderUtil.GetHeader(mine.npsTCP)
            // 	if err != nil {
            // 		return
            // 	}
            //
            // 	//创建数量
            // 	count, _ := strconv.ParseInt(header, 10, 64)
            //
            // 	//创建连接池
            // 	udp_pool.Create(int(count))
            //
            //服务器端回复了心跳
            head_flag::MAIN_HEART_BEAT => {
                //println("-->收到服务器心跳数据:${System.currentTimeMillis()}")
                //fmt.Printf("当前UDP连接池:%d UDP桥接数:%d \n", udp_pool.Count(), udp_bridge.Count())
                // lastHeartTime = time.Now().UnixMilli()
                application::LAST_HEART_TIME.store(time_util::current_millis(), Ordering::Relaxed)
            }

            ////服务器向客户端同步当前处于激活状态的UDP连接池端口
            //case HeaderUtil.SYNC_ACTIVE_POOL_UDP_PORT : {
            //    val ports = HeaderUtil.getHeader(this.npcTCP) ?: continue
            //    UDPPoolManager.syncServerActivePort(ports)
            //}
            //
            // //向客户端同步当前保留的UDP连接端口
            // case HeaderUtil.SYNC_ACTIVE_BRIDGE_UDP_PORT:
            // 	ports, err := HeaderUtil.GetHeader(mine.npsTCP)
            // 	if err != nil {
            // 		return
            // 	}
            // 	fmt.Println(ports)
            // 	//UDPBriageManager.syncServerActivePort(ports)
            //
            // }
            _ => {
                //未知的标记,无法知道后面跟着多少字节数据,继续读取会导致数据错位
                //直接断开连接,等待心跳检测重新连接
                return Err(NpcError::UnknowFlagError(flag));
            }
        }
    }
}

// 定期心跳
async fn heart(writer: &mut MainWriter) -> Result<(), NpcError> {
    loop {
        //每个一段时间发送一次心跳包

        sleep(Duration::from_millis(application::HEART_TIME)).await;
        writer.write_u8(head_flag::MAIN_HEART_BEAT).await?
    }
}

/// 关闭主连接、连接池和桥接,直到全部关闭
/// 主连接断开后,连接池和桥接还可能在运行,所以不能只判断IS_NPC_RUNNING
async fn shutdown_all() {
    loop {
        application::NPC_CLOSER.notify_waiters();
        if !*application::IS_NPC_RUNNING.lock().unwrap()
            && application::POOL_COUNT.load(Ordering::Relaxed) == 0
            && application::BRIDGE_COUNT.load(Ordering::Relaxed) == 0
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/**
 * 关闭服务
 */
async fn shutdown_npc() {
    while *application::IS_NPC_RUNNING.lock().unwrap() {
        println!("-->正在关闭NPC服务...");
        application::NPC_CLOSER.notify_waiters();
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
