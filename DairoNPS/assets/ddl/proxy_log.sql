-- 正向代理访问日志
CREATE TABLE IF NOT EXISTS proxy_log
(
    id               INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    proxy_id         INTEGER                           NOT NULL,           -- 正向代理id
    start_at         INTEGER                           NOT NULL,           -- 开始时间(毫秒)
    duration         INTEGER                           NOT NULL DEFAULT 0, -- 持续时间(毫秒)
    ip               VARCHAR(64)                       NOT NULL,           -- 使用者的ip地址
    username         VARCHAR(64),                                          -- 认证用户名
    method           VARCHAR(16)                       NOT NULL,           -- 请求方法 CONNECT(HTTPS) GET/POST等(HTTP)
    host             VARCHAR(255)                      NOT NULL,           -- 目标域名或ip
    port             INTEGER                           NOT NULL,           -- 目标端口
    result           INTEGER                           NOT NULL,           -- 结果 1:成功 2:被黑白名单拒绝 3:认证失败 4:连接目标失败 5:禁止访问内网地址
    error            TEXT,                                                 -- 失败原因
    in_len           INTEGER                           NOT NULL DEFAULT 0, -- 入网流量(发给目标的数据)
    out_len          INTEGER                           NOT NULL DEFAULT 0  -- 出网流量(目标返回的数据)
);
CREATE INDEX IF NOT EXISTS proxy_log_idx_proxy_id_start_at ON proxy_log (proxy_id, start_at);
CREATE INDEX IF NOT EXISTS proxy_log_idx_start_at ON proxy_log (start_at);
