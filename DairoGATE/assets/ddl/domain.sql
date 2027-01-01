-- 域名解析
CREATE TABLE IF NOT EXISTS domain
(
    id               INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    domain           VARCHAR(253)                      NOT NULL UNIQUE,    -- 域名(小写)
    targets          TEXT                              NOT NULL,           -- 转发目标(JSON数组),例如[{"type":1,"id":5}],type 1:隧道 2:端口转发,目标被删除后保留原ID
    lb_mode          INTEGER                           NOT NULL DEFAULT 1, -- 负载均衡模式 1:随机 2:轮询 3:主备 4:IP哈希 5:最少连接
    http_port        INTEGER,                                              -- HTTP端口,不填表示不支持HTTP访问
    https_port       INTEGER,                                              -- HTTPS端口,不填表示不支持HTTPS访问
    force_https      BOOLEAN                           NOT NULL DEFAULT 0, -- HTTP访问时是否跳转到HTTPS
    cert_pem         TEXT,                                                 -- 证书(PEM格式,含证书链)
    key_pem          TEXT,                                                 -- 私钥(PEM格式)
    cert_expire_at   INTEGER,                                              -- 证书到期时间(毫秒)
    request_headers  TEXT,                                                 -- 自定义请求头(JSON数组)
    is_enabled       BOOLEAN                           NOT NULL DEFAULT 1, -- 启用状态 1:开启  0:停止
    created_at       INTEGER                           NOT NULL,           -- 创建时间
    remark           TEXT                                                  -- 备注
);
