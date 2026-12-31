import Combine
import Foundation
class SettingViewModel: ObservableObject {
    @Published var state = SettingState()
    func save(){
        var npcSetting = self.state.npcSetting
        if(npcSetting.tcpPort.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty){
            npcSetting.tcpPort = "1881"
        }
        if(npcSetting.host.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty){
            self.state.error = "服务器不能为空"
            return
        }
        if(npcSetting.key.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty){
            self.state.error = "秘钥不能为空"
            return
        }
        if Int32(npcSetting.tcpPort).map({ (1...65535).contains($0) }) != true {
            self.state.error = "端口必须是 1~65535 之间的整数"
            return
        }
        self.state.error = nil
        NpcRepository.saveSetting(npcSetting)
        NpcRepository.saveSet(true)
        NpcRepository.setOpened(true)
        DairoNPCApp.relaunch()
    }
}
