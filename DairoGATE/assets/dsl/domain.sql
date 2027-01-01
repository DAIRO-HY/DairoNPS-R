-- 查询所有启用的域名解析
-- @name select_enabled
-- @return List<Domain>
select * from domain where is_enabled = 1;

-- ------------------------------

-- 设置可用状态
-- @name toggle_enable
-- @param id:i64
-- @param is_enabled:bool
update domain set is_enabled = :is_enabled where id = :id;

-- ------------------------------

-- 查询把指定端口用作HTTP端口的域名数量(排除指定id的域名)
-- @name count_by_http_port
-- @param port:i64
-- @param exclude_id:i64
-- @return i64
select count(*) from domain where http_port = :port and id != :exclude_id;

-- ------------------------------

-- 查询把指定端口用作HTTPS端口的域名数量(排除指定id的域名)
-- @name count_by_https_port
-- @param port:i64
-- @param exclude_id:i64
-- @return i64
select count(*) from domain where https_port = :port and id != :exclude_id;
