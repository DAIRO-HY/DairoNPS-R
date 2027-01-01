//! 正向代理的访问日志
//!
//! - 连接建立时写入一条结果为「进行中」的日志,连接结束时再更新流量、持续时间和结果
//!   (浏览器的HTTPS连接可能空闲保持好几分钟,等结束再写的话,刚访问的网站在日志里看不到)
//! - 被拒绝、连接失败的请求直接写入最终结果
//! - 代理连接里只把日志放进内存队列,不等待数据库
//! - 后台任务每秒把队列里的日志批量写入数据库(一个事务)
//! - 队列满了(数据库写不过来)时丢弃日志,不影响代理本身
//! - 每小时按每个代理的保存天数删除过期日志

use sqlx::Row;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Duration;
use tokio::sync::mpsc;

/// 结果: 进行中(连接还没有结束)
pub const RESULT_ACTIVE: i64 = 0;

/// 结果: 成功
pub const RESULT_OK: i64 = 1;

/// 结果: 被黑白名单拒绝
pub const RESULT_ACL_DENIED: i64 = 2;

/// 结果: 认证失败
pub const RESULT_AUTH_FAILED: i64 = 3;

/// 结果: 连接目标失败
pub const RESULT_CONNECT_FAILED: i64 = 4;

/// 结果: 禁止访问内网地址
pub const RESULT_PRIVATE_DENIED: i64 = 5;

/// 队列最多缓存的日志条数
const QUEUE_SIZE: usize = 20_000;

/// 一次批量写入的最多条数
const BATCH_SIZE: usize = 2_000;

/// 删除过期日志时每次最多删除的条数,防止一次删除太多长时间锁住数据库
const DELETE_CHUNK: i64 = 5_000;

/// 一天的毫秒数
const DAY_MILLIS: i64 = 24 * 60 * 60 * 1000;

static LOG_TX: OnceLock<mpsc::Sender<LogMsg>> = OnceLock::new();

/// 下一条日志的id
/// 连接结束时要按id更新日志,而日志是批量写入的,拿不到数据库生成的id,所以由程序分配
/// 只有这个程序写这张表,启动时从表里最大的id开始
static NEXT_ID: AtomicI64 = AtomicI64::new(0);

/// 队列满了被丢弃的日志条数
pub static DROPPED_COUNT: AtomicU64 = AtomicU64::new(0);

/// 队列里的消息
#[derive(Debug)]
enum LogMsg {
    /// 新增一条日志
    Insert(LogEntry),

    /// 连接结束,更新日志
    Finish(LogFinish),
}

/// 一条访问日志
#[derive(Debug)]
pub struct LogEntry {
    pub id: i64,
    pub proxy_id: i64,

    /// 开始时间(毫秒)
    pub start_at: i64,

    /// 持续时间(毫秒)
    pub duration: i64,
    pub ip: String,
    pub username: Option<String>,
    pub method: String,
    pub host: String,
    pub port: i64,
    pub result: i64,
    pub error: Option<String>,
    pub in_len: i64,
    pub out_len: i64,
}

/// 连接结束时更新的内容
#[derive(Debug)]
pub struct LogFinish {
    pub id: i64,
    pub duration: i64,
    pub result: i64,
    pub error: Option<String>,
    pub in_len: i64,
    pub out_len: i64,
}

/// 分配一个日志id
pub fn next_id() -> i64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

/// 添加一条日志(只放进内存队列,不会等待)
/// entry.id 用 next_id() 分配
pub fn push(entry: LogEntry) {
    send(LogMsg::Insert(entry));
}

/// 连接结束,更新日志(只放进内存队列,不会等待)
pub fn finish(finish: LogFinish) {
    send(LogMsg::Finish(finish));
}

fn send(msg: LogMsg) {
    let Some(tx) = LOG_TX.get() else {
        return;
    };
    if tx.try_send(msg).is_err() {
        DROPPED_COUNT.fetch_add(1, Ordering::Relaxed);
    }
}

/// 初始化: 确定日志id的起点,处理上次停止时还在进行中的日志,启动日志写入和过期清理任务
/// 必须在开始监听代理之前调用
pub async fn init() {
    let pool = lib_db::get();
    let max_id: i64 = sqlx::query_scalar("select coalesce(max(id), 0) from proxy_log")
        .fetch_one(&pool)
        .await
        .unwrap_or(0);
    NEXT_ID.store(max_id + 1, Ordering::Relaxed);

    //上次停止时还在进行中的连接,已经不会再结束了
    if let Err(e) = sqlx::query("update proxy_log set result = ?, error = ? where result = ?")
        .bind(RESULT_OK)
        .bind("服务停止时连接被中断，流量和持续时间没有记录")
        .bind(RESULT_ACTIVE)
        .execute(&pool)
        .await
    {
        eprintln!("处理进行中的正向代理日志失败:{}", e);
    }

    let (tx, rx) = mpsc::channel(QUEUE_SIZE);
    if LOG_TX.set(tx).is_err() {
        return;
    }
    tokio::spawn(write_loop(rx));
    tokio::spawn(delete_expired_loop());
}

/// 每秒把队列里的日志批量写入数据库
async fn write_loop(mut rx: mpsc::Receiver<LogMsg>) {
    let mut list = Vec::with_capacity(BATCH_SIZE);
    loop {
        //等到有日志为止,然后再等一会儿,攒一批一起写
        if rx.recv_many(&mut list, BATCH_SIZE).await == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        let remain = BATCH_SIZE.saturating_sub(list.len());
        if remain > 0 {
            while let Ok(it) = rx.try_recv() {
                list.push(it);
                if list.len() >= BATCH_SIZE {
                    break;
                }
            }
        }
        if let Err(e) = insert(&list).await {
            eprintln!("写入正向代理日志失败:{}", e);
        }
        list.clear();
    }
}

/// 批量写入日志(按队列顺序执行,同一条日志的新增一定在更新之前)
async fn insert(list: &[LogMsg]) -> Result<(), sqlx::Error> {
    let mut tx = lib_db::get().begin().await?;
    for msg in list {
        let it = match msg {
            LogMsg::Insert(it) => it,
            LogMsg::Finish(it) => {
                sqlx::query("update proxy_log set duration = ?, result = ?, error = ?, in_len = ?, out_len = ? where id = ?")
                    .bind(it.duration)
                    .bind(it.result)
                    .bind(&it.error)
                    .bind(it.in_len)
                    .bind(it.out_len)
                    .bind(it.id)
                    .execute(&mut *tx)
                    .await?;
                continue;
            }
        };
        sqlx::query(
            "insert into proxy_log(id, proxy_id, start_at, duration, ip, username, method, host, port, result, error, in_len, out_len) \
             values(?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(it.id)
        .bind(it.proxy_id)
        .bind(it.start_at)
        .bind(it.duration)
        .bind(&it.ip)
        .bind(&it.username)
        .bind(&it.method)
        .bind(&it.host)
        .bind(it.port)
        .bind(it.result)
        .bind(&it.error)
        .bind(it.in_len)
        .bind(it.out_len)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// 每小时删除一次过期日志
async fn delete_expired_loop() {
    //启动后稍等一会儿再删除,不和启动时的其他任务抢数据库
    tokio::time::sleep(Duration::from_secs(60)).await;
    loop {
        if let Err(e) = delete_expired().await {
            eprintln!("删除过期的正向代理日志失败:{}", e);
        }
        tokio::time::sleep(Duration::from_secs(60 * 60)).await;
    }
}

/// 按每个代理的保存天数删除过期日志,已经删除的代理的日志全部删除
async fn delete_expired() -> Result<(), sqlx::Error> {
    let pool = lib_db::get();
    let now = lib_np_common::time_util::current_millis() as i64;
    let rows = sqlx::query("select id, log_days from proxy").fetch_all(&pool).await?;
    for row in rows {
        let id: i64 = row.get(0);
        let days: i64 = row.get(1);
        let before = now - days.max(1) * DAY_MILLIS;
        delete_chunked(
            "delete from proxy_log where id in (select id from proxy_log where proxy_id = ? and start_at < ? limit ?)",
            id,
            before,
        )
        .await?;
    }
    loop {
        let n = sqlx::query(
            "delete from proxy_log where id in (select id from proxy_log where proxy_id not in (select id from proxy) limit ?)",
        )
        .bind(DELETE_CHUNK)
        .execute(&pool)
        .await?
        .rows_affected();
        if n < DELETE_CHUNK as u64 {
            return Ok(());
        }
    }
}

/// 分批删除,每批之间让出数据库给其他操作
async fn delete_chunked(sql: &str, proxy_id: i64, before: i64) -> Result<(), sqlx::Error> {
    let pool = lib_db::get();
    loop {
        let n = sqlx::query(sql)
            .bind(proxy_id)
            .bind(before)
            .bind(DELETE_CHUNK)
            .execute(&pool)
            .await?
            .rows_affected();
        if n < DELETE_CHUNK as u64 {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// 删除一个代理的所有日志
pub async fn delete_by_proxy(proxy_id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("delete from proxy_log where proxy_id = ?")
        .bind(proxy_id)
        .execute(&lib_db::get())
        .await?;
    Ok(())
}
