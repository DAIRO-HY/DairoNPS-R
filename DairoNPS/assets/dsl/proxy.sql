-- 查询所有启用的正向代理
-- @name select_enabled
-- @return List<Proxy>
select * from proxy where is_enabled = 1;

-- ------------------------------

-- 设置可用状态
-- @name toggle_enable
-- @param id:i64
-- @param is_enabled:bool
update proxy set is_enabled = :is_enabled where id = :id;

-- ------------------------------

-- 累加入出网流量(参数为本次增量)
-- @name set_data_len
-- @param id:i64
-- @param in_len:i64
-- @param out_len:i64
update proxy set in_len = in_len + :in_len, out_len = out_len + :out_len where id = :id;

-- ------------------------------

-- 设置错误消息
-- @name set_error
-- @param id:i64
-- @param error:String
update proxy set error = :error where id = :id;

-- ------------------------------

-- 清除错误消息
-- @name clear_error
-- @param id:i64
update proxy set error = null where id = :id;

-- ------------------------------

-- 查询使用指定端口的正向代理数量(排除指定id的正向代理)
-- @name count_by_server_port
-- @param server_port:i64
-- @param exclude_id:i64
-- @return i64
select count(*) from proxy where server_port = :server_port and id != :exclude_id;
