package cn.dairo.npc.page.home

import cn.dairo.npc.bean.NpcInfo
import cn.dairo.npc.bean.NpcSetting
import cn.dairo.npc.bean.NpcStatus

/**
 * 网速曲线保留的点数(每秒一个点)
 */
const val SPEED_HISTORY_COUNT = 60

/**
 * 连接状态
 */
enum class ConnState {

    //已连接
    CONNECTED,

    //已启动但没有连上服务端
    DISCONNECTED,

    //没有启动
    STOPPED,
}

data class HomeState(

    //NPC客户端配置信息
    val npcSetting: NpcSetting = NpcSetting(),

    //NPC客户端信息
    val npcInfo: NpcInfo = NpcInfo(),

    //NPC连接信息
    val npcStatus: NpcStatus = NpcStatus(),

    //标记是否已经打开过
    val isOpened: Boolean = false,

    //上行网速(字节/秒)，手机发往服务端
    val upSpeed: Long = 0,

    //下行网速(字节/秒)，服务端发往手机
    val downSpeed: Long = 0,

    //最近60秒上行网速
    val upSpeedHistory: List<Float> = List(SPEED_HISTORY_COUNT) { 0f },

    //最近60秒下行网速
    val downSpeedHistory: List<Float> = List(SPEED_HISTORY_COUNT) { 0f },
) {

    //连接状态
    val connState: ConnState
        get() = when {
            !isOpened -> ConnState.STOPPED
            npcStatus.isRunning -> ConnState.CONNECTED
            else -> ConnState.DISCONNECTED
        }
}
