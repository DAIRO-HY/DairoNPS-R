//
//  DeviceInfo.swift
//  DairoNPC
//

import Foundation
import UIKit

/**
 * 设备信息,连接服务端时上报,显示在服务端后台的客户端列表中
 * 只使用型号代号和系统版本,不需要任何权限
 * 注意: 不要使用UIDevice.current.name(用户设置的设备名称),iOS16开始需要向苹果申请特殊权限
 */
enum DeviceInfo {

    /**
     * 例如: iPhone16,1 / iOS 18.2、iPad16,5 / iPadOS 18.2
     * 服务端会把型号代号转换成名称显示,例如 iPhone 15 Pro (iPhone16,1)
     */
    static var description: String {
        let processInfo = ProcessInfo.processInfo
        if processInfo.isiOSAppOnMac {
            //在Apple Silicon的Mac上运行的iOS App
            let v = processInfo.operatingSystemVersion
            return "Mac (iOS App) / macOS \(v.majorVersion).\(v.minorVersion)"
        }
        let system = "\(UIDevice.current.systemName) \(UIDevice.current.systemVersion)"
        #if targetEnvironment(simulator)
        let model = processInfo.environment["SIMULATOR_MODEL_IDENTIFIER"] ?? machine()
        return "Simulator \(model) / \(system)"
        #else
        return "\(machine()) / \(system)"
        #endif
    }

    /**
     * 型号代号,例如 iPhone16,1
     */
    private static func machine() -> String {
        var info = utsname()
        uname(&info)
        return withUnsafeBytes(of: &info.machine) { buffer in
            String(decoding: buffer.prefix(while: { $0 != 0 }), as: UTF8.self)
        }
    }
}
