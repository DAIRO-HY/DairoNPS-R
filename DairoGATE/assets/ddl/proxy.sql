-- 正向代理(HTTP代理)
CREATE TABLE IF NOT EXISTS proxy
(
    id               INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    name             VARCHAR(32)                       NOT NULL UNIQUE,    -- 代理名称
    server_port      INTEGER                           NOT NULL,           -- 服务器端监听端口
    exit_client_id   INTEGER                           NOT NULL DEFAULT 0, -- 出口 0:NPS服务器直接访问目标 大于0:经过这个客户端访问目标
    username         VARCHAR(64),                                          -- 认证用户名,不填表示不需要认证
    password         VARCHAR(64),                                          -- 认证密码
    acl_mode         INTEGER                           NOT NULL DEFAULT 0, -- 域名黑白名单 0:关闭 1:白名单 2:黑名单
    acl_list         TEXT,                                                 -- 域名名单,一行一个,*.example.com 表示所有子域名
    deny_private     BOOLEAN                           NOT NULL DEFAULT 1, -- 禁止访问内网地址(本机、局域网)
    log_enabled      BOOLEAN                           NOT NULL DEFAULT 0, -- 是否记录访问日志
    log_days         INTEGER                           NOT NULL DEFAULT 7, -- 日志保存天数
    in_len           INTEGER                           NOT NULL DEFAULT 0, -- 入网流量
    out_len          INTEGER                           NOT NULL DEFAULT 0, -- 出网流量
    is_enabled       BOOLEAN                           NOT NULL DEFAULT 1, -- 启用状态 1:开启  0:停止
    created_at       INTEGER                           NOT NULL,           -- 创建时间
    remark           TEXT,                                                 -- 备注
    error            TEXT                                                  -- 错误信息
);
