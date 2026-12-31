//! 转发目标的故障记录
//! 连接目标失败后标记为故障,一段时间内不再分配给它;时间到了之后再试一次,成功就恢复
//! 按目标记录(不按域名),多个域名使用同一个目标时共用故障状态

use crate::domain::TargetRef;
use dashmap::DashMap;
use lib_np_common::time_util;
use std::sync::LazyLock;

/// 故障后暂停分配的时间(毫秒)
pub const DOWN_TIME: u64 = 10_000;

/// 故障记录
#[derive(Clone)]
pub struct Down {
    /// 到这个时间之前不再分配(毫秒)
    pub until: u64,

    /// 故障原因
    pub error: String,
}

/// 转发目标 -> 故障记录
static DOWN_MAP: LazyLock<DashMap<TargetRef, Down>> = LazyLock::new(DashMap::new);

/// 目标是否处于故障暂停期
pub fn is_down(target: &TargetRef) -> bool {
    DOWN_MAP
        .get(target)
        .is_some_and(|it| it.until > time_util::current_millis())
}

/// 标记为故障
pub fn mark_down(target: &TargetRef, error: String) {
    DOWN_MAP.insert(
        *target,
        Down {
            until: time_util::current_millis() + DOWN_TIME,
            error,
        },
    );
}

/// 连接成功,清除故障记录
pub fn clear(target: &TargetRef) {
    //绝大多数时候没有故障记录,先读再删,避免每次都加写锁
    if DOWN_MAP.contains_key(target) {
        DOWN_MAP.remove(target);
    }
}

/// 获取故障记录(还在暂停期内的)
pub fn get(target: &TargetRef) -> Option<Down> {
    DOWN_MAP
        .get(target)
        .filter(|it| it.until > time_util::current_millis())
        .map(|it| it.clone())
}
