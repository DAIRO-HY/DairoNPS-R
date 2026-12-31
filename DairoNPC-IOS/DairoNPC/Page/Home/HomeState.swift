import SwiftUI

/**
 * 连接状态
 */
enum ConnState {

    //已连接
    case connected

    //已启动但没有连上服务端
    case disconnected

    //没有启动
    case stopped
}

struct HomeState{

    //网速曲线保留的点数(每秒一个点)
    static let SPEED_HISTORY_COUNT = 60

    //NPC客户端配置信息
    let npcSetting: NpcSetting

    //NPC客户端信息
    var npcInfo: NpcInfo

    //NPC连接信息
    var npcStatus: NpcStatus

    //标记是否已经打开过
    var isOpened: Bool

    //上行网速(字节/秒)，手机发往服务端
    var upSpeed: Int64 = 0

    //下行网速(字节/秒)，服务端发往手机
    var downSpeed: Int64 = 0

    //最近60秒上行网速
    var upSpeedHistory: [Double] = Array(repeating: 0, count: HomeState.SPEED_HISTORY_COUNT)

    //最近60秒下行网速
    var downSpeedHistory: [Double] = Array(repeating: 0, count: HomeState.SPEED_HISTORY_COUNT)

    //连接状态
    var connState: ConnState {
        if !self.isOpened {
            return .stopped
        }
        return self.npcStatus.isRunning ? .connected : .disconnected
    }
}
