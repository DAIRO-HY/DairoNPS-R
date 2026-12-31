package cn.dairo.npc.page.setting

import cn.dairo.npc.bean.NpcSetting

data class SettingState(
    val npcSetting: NpcSetting = NpcSetting(),

    // 错误消息
    val error: String? = null,
)