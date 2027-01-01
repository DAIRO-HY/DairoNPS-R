use rust_embed::RustEmbed;
use sqlx::sqlite::SqlitePoolOptions;
use sqlx::SqlitePool;
use sqlx_context::DbContext;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(RustEmbed)]
#[folder = "../DairoGATE/assets/ddl/"]
struct Assets;

// VERSION 数据库版本号
const VERSION: i32 = 7;

/// 数据库文件名
const DB_FILE_NAME: &str = "dairo-gate.sqlite";

/// 旧版本(DairoNPS)的数据库文件名,启动时复制成新的文件名
const LEGACY_DB_FILE_NAME: &str = "dairo-nps.sqlite";

/// 获取数据目录下的数据库文件路径
pub fn db_path(data_dir: &str) -> PathBuf {
    Path::new(data_dir).join(DB_FILE_NAME)
}


/// 全局数据库连接池
static DB_CONN: OnceLock<SqlitePool> = OnceLock::new();
// || {
//     SqlitePoolOptions::new()
//         .max_connections(5)
//         .connect_lazy("sqlite://data/farming2.sqlite?mode=rwc")
//         .unwrap()
// });

/// 消耗一个链接
pub fn get() -> SqlitePool {
    DB_CONN.get().unwrap().clone()
}

/// 消耗一个链接
pub fn get_context() -> DbContext {
    DbContext::new(DB_CONN.get().unwrap().clone())
}

// 初始化数据库连接和表结构
// - data_dir 数据目录,数据库文件保存在该目录下
pub async fn init(data_dir: &str) {
    //SQLite不会自动创建目录,先确保数据目录存在
    std::fs::create_dir_all(data_dir).unwrap();
    let db_path = db_path(data_dir);
    if let Err(e) = copy_legacy_db(data_dir, &db_path).await {
        eprintln!("-->复制旧版本数据库失败: {}", e);
        std::process::exit(1);
    }
    let db_url = format!("sqlite://{}?mode=rwc", db_path.to_str().unwrap());
    eprintln!("-->数据库初始化中...");
    init_db(&db_url).await.unwrap_or_else(|it| {
        eprintln!("-->数据库初始化失败: {}", it);
        std::process::exit(1);
    });
    DB_CONN
        .set(
            SqlitePoolOptions::new()
                .max_connections(5)
                .connect_lazy(&db_url)
                .unwrap(),
        )
        .unwrap();

    eprintln!("-->数据库初始化完成。");
}

/// 项目从DairoNPS改名为DairoGATE,数据库文件名也从dairo-nps.sqlite改成了dairo-gate.sqlite
/// 新文件不存在而旧文件存在时,把旧数据库复制成新文件,旧文件保留不动
/// - 用复制而不是改名: 旧版本程序可能还在运行,改名后它会新建一个空的旧文件继续写,数据就分成了两份
/// - 用VACUUM INTO复制: 得到的是一致的快照,即使旧版本程序正在写入也不会复制出损坏的文件
/// - 先复制到临时文件,完成后再改名,中途失败不会留下不完整的新文件
async fn copy_legacy_db(data_dir: &str, db_path: &Path) -> Result<(), Box<dyn Error>> {
    let legacy_path = Path::new(data_dir).join(LEGACY_DB_FILE_NAME);
    if db_path.exists() || !legacy_path.exists() {
        return Ok(());
    }
    eprintln!("-->发现旧版本数据库{}，正在复制为{}...", legacy_path.display(), db_path.display());
    let tmp_path = db_path.with_extension("sqlite.tmp");
    if tmp_path.exists() {
        std::fs::remove_file(&tmp_path)?;
    }
    let legacy_url = format!("sqlite://{}?mode=rw", legacy_path.to_str().unwrap());
    let pool = SqlitePoolOptions::new().max_connections(1).connect(&legacy_url).await?;
    let result = sqlx::query("VACUUM INTO ?").bind(tmp_path.to_str().unwrap()).execute(&pool).await;
    pool.close().await;
    result?;
    std::fs::rename(&tmp_path, db_path)?;
    eprintln!(
        "-->复制完成。旧数据库{}不再使用，确认数据正常后可以删除。",
        legacy_path.display()
    );
    Ok(())
}

async fn init_db(db_url: &str) -> Result<(), Box<dyn Error>> {
    //升级数据库时使用单独的连接,升级完成后关闭
    //sqlx会在连接上缓存表结构,修改表结构(如删除字段)之后,这条连接上缓存的还是旧的表结构,继续使用会导致预编译SQL失败
    let pool = SqlitePoolOptions::new().max_connections(1).connect(db_url).await?;

    //升级数据库（如果需要）
    let result = upgrade(DbContext::new(pool.clone())).await;
    pool.close().await;
    result
}

// 数据库升级
async fn upgrade(mut ctx: DbContext) -> Result<(), Box<dyn Error>> {
    let version: i64 = sqlx::query_scalar("PRAGMA USER_VERSION")
        .fetch_one(&mut ctx)
        .await
        .unwrap_or(0);

    //先升级已有的表,再创建表
    //顺序不能反: DDL里可能有新字段的索引(例如traffic_stats的proxy_id),旧表还没有这个字段时执行DDL会报错
    //版本2、3、5、6里对client、channel、traffic_stats的修改(删除字段、新增字段)不再单独执行,
    //版本7按最新的DDL重建这几张表,只复制新旧表都有的字段,已经包含了这些修改

    if version >= 1 && version < 4 {
        //3.0.0开始端口转发支持UDP,端口转发表新增mode字段,并去掉server_port的唯一约束(同一端口号可以同时用于TCP和UDP)
        rebuild_table(&mut ctx, "forward", "forward.sql").await?;
    }

    if version >= 1 && version < 5 {
        //3.0.0开始支持域名解析,TCP端口转发可以只通过域名访问,服务端端口改为可以不填
        rebuild_table(&mut ctx, "forward", "forward.sql").await?;
    }

    if version >= 1 && version < 7 {
        //项目改名为DairoGATE,表名改为按功能命名: client改为npc(穿透客户端),channel改为npc_tunnel(穿透客户端的隧道)
        //不用 alter table rename: 它会把建表语句里的表名、字段名改成带引号的形式,sqlx-dsl-dao解析不了
        sqlx::query("begin").execute(&mut ctx).await?;
        let result = async {
            migrate_table_in_tx(&mut ctx, "client", "npc", "npc.sql", &[("client_version", "npc_version")]).await?;
            migrate_table_in_tx(&mut ctx, "channel", "npc_tunnel", "npc_tunnel.sql", &[("client_id", "npc_id")]).await?;
            migrate_table_in_tx(
                &mut ctx,
                "traffic_stats",
                "traffic_stats",
                "traffic_stats.sql",
                &[("client_id", "npc_id"), ("channel_id", "npc_tunnel_id")],
            )
            .await?;
            migrate_table_in_tx(&mut ctx, "proxy", "proxy", "proxy.sql", &[("exit_client_id", "exit_npc_id")]).await?;
            Ok::<(), Box<dyn Error>>(())
        }
        .await;
        let end = if result.is_ok() { "commit" } else { "rollback" };
        sqlx::query(end).execute(&mut ctx).await?;
        result?;
    }

    //创建表(新版本新增的表)
    create_table(&mut ctx).await?;
    if version < 1 {
        //第一次创建数据库时往系统配置表插入一条数据
        sqlx::query("insert into system_config(in_len,out_len)values(0,0)")
            .execute(&mut ctx)
            .await?;
    }

    //设置数据库版本号(版本号没变时不写库,否则build.rs监听的数据库文件每次都会变,导致每次编译都重跑build.rs)
    if version != VERSION as i64 {
        sqlx::query(&(format!("PRAGMA USER_VERSION = {}", VERSION)))
            .execute(&mut ctx)
            .await?;
    }
    Ok(())
}

/// 按DDL文件重建表,用来给表添加字段,已有数据会保留
/// 不使用 alter table add column 的原因: 它会把新字段追加在建表语句最后一行(例如", device VARCHAR(64))"),
/// 而sqlx-dsl-dao是逐行解析建表语句的,识别不了这个字段,生成的Entity会缺少该字段
/// 注意: 必须在只有一条连接的连接池上执行,否则BEGIN和COMMIT可能不在同一条连接上
async fn rebuild_table(ctx: &mut DbContext, table: &str, ddl_file: &str) -> Result<(), Box<dyn Error>> {
    sqlx::query("begin").execute(&mut *ctx).await?;
    let result = migrate_table_in_tx(ctx, table, table, ddl_file, &[]).await;
    let end = if result.is_ok() { "commit" } else { "rollback" };
    sqlx::query(end).execute(&mut *ctx).await?;
    result
}

/// 按DDL文件把旧表的数据迁移到新表(表名可以不同),然后删除旧表
/// - old_table 旧表名,不存在时什么也不做(由create_table创建新表)
/// - new_table 新表名,由ddl_file创建,可以和旧表名相同
/// - renames 改了名的字段(旧字段名, 新字段名),其他字段按同名复制,新表没有的字段丢弃,旧表没有的字段使用默认值
/// 注意: 必须在事务里执行
async fn migrate_table_in_tx(
    ctx: &mut DbContext,
    old_table: &str,
    new_table: &str,
    ddl_file: &str,
    renames: &[(&str, &str)],
) -> Result<(), Box<dyn Error>> {
    let exists: i64 = sqlx::query_scalar("select count(*) from sqlite_master where type = 'table' and name = ?")
        .bind(old_table)
        .fetch_one(&mut *ctx)
        .await?;
    if exists == 0 {
        return Ok(());
    }

    //先把旧表改名,避免新旧表同名,以及旧表的索引和新表的索引同名
    let tmp_table = format!("{}_old", old_table);
    sqlx::query(&format!("alter table {} rename to {}", old_table, tmp_table))
        .execute(&mut *ctx)
        .await?;

    //按DDL创建新表
    execute_sql_file(ctx, ddl_file).await?;

    //按新表的字段找旧表里对应的字段
    let new_columns: Vec<String> = sqlx::query_scalar("select name from pragma_table_info(?)")
        .bind(new_table)
        .fetch_all(&mut *ctx)
        .await?;
    let old_columns: Vec<String> = sqlx::query_scalar("select name from pragma_table_info(?)")
        .bind(&tmp_table)
        .fetch_all(&mut *ctx)
        .await?;
    let mut insert_columns = Vec::new();
    let mut select_columns = Vec::new();
    for column in &new_columns {
        let source = renames
            .iter()
            .find(|(_, new)| new == column)
            .map(|(old, _)| old.to_string())
            .unwrap_or_else(|| column.clone());
        if old_columns.contains(&source) {
            insert_columns.push(column.clone());
            select_columns.push(source);
        }
    }
    sqlx::query(&format!(
        "insert into {} ({}) select {} from {}",
        new_table,
        insert_columns.join(", "),
        select_columns.join(", "),
        tmp_table
    ))
    .execute(&mut *ctx)
    .await?;

    //保留自增序号,防止删除过的ID被重新使用
    sqlx::query("delete from sqlite_sequence where name = ?")
        .bind(new_table)
        .execute(&mut *ctx)
        .await?;
    sqlx::query("update sqlite_sequence set name = ? where name = ?")
        .bind(new_table)
        .bind(&tmp_table)
        .execute(&mut *ctx)
        .await?;
    sqlx::query(&format!("drop table {}", tmp_table))
        .execute(&mut *ctx)
        .await?;

    //旧表的索引在改名时跟着旧表走了,建新表时同名索引已存在会被跳过,删除旧表后索引也没了,这里再执行一次DDL把索引建回来
    execute_sql_file(ctx, ddl_file).await?;
    Ok(())
}

// 创建表(按外键依赖顺序排列)
async fn create_table(ctx: &mut DbContext) -> Result<(), Box<dyn Error>> {
    for sql_file in [
        "npc.sql",
        "npc_tunnel.sql",
        "traffic_stats.sql",
        "system_config.sql",
        "forward.sql",
        "domain.sql",
        "proxy.sql",
        "proxy_log.sql",
    ] {
        execute_sql_file(ctx, sql_file).await?;
    }
    Ok(())
}

/// 执行 SQL 文件中的多条 SQL 语句
async fn execute_sql_file(ctx: &mut DbContext, sql_file: &str) -> Result<(), Box<dyn Error>> {
    let Some(sql_mbed) = Assets::get(sql_file) else {
        return Err(From::from(format!("{} not found", sql_file)));
    };
    let sql_str = std::str::from_utf8(sql_mbed.data.as_ref())?;
    for s in sql_str.split(";") {
        if s.trim().is_empty() {
            continue;
        }
        // eprintln!("-->执行 SQL 文件: {}\n{}", sql_file, s);
        sqlx::query(s).execute(&mut *ctx).await?;
    }
    Ok(())
}
