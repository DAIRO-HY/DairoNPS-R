-- 流量统计表
CREATE TABLE IF NOT EXISTS traffic_stats
(
    npc_id        INTEGER NOT NULL,           -- 穿透客户端id
    npc_tunnel_id INTEGER NOT NULL,           -- 隧道id
    forward_id    INTEGER NOT NULL,           -- 端口转发id
    proxy_id      INTEGER NOT NULL DEFAULT 0, -- 正向代理id
    in_len        INTEGER NOT NULL DEFAULT 0, -- 入网流量
    out_len       INTEGER NOT NULL DEFAULT 0, -- 出网流量
    date          INTEGER NOT NULL            -- 统计时间（年月日时分秒）
);
CREATE INDEX IF NOT EXISTS traffic_stats_idx_npc_id ON traffic_stats (npc_id);
CREATE INDEX IF NOT EXISTS traffic_stats_idx_npc_tunnel_id ON traffic_stats (npc_tunnel_id);
CREATE INDEX IF NOT EXISTS traffic_stats_idx_forward_id ON traffic_stats (forward_id);
CREATE INDEX IF NOT EXISTS traffic_stats_idx_proxy_id ON traffic_stats (proxy_id);
