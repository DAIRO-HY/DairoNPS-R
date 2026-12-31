package cn.dairo.npc.page.setting

import android.app.Application
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import cn.dairo.npc.repository.NpcRepository
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

class SettingViewModel(private val application: Application) : AndroidViewModel(application) {

    private val repo = NpcRepository(application)

    private val _state = MutableStateFlow(
        SettingState()
    )
    val state = this._state.asStateFlow()
    init {
        load()
    }

    /**
     * 暴露更新函数
     */
    fun update(block: (SettingState) -> SettingState){
        this._state.update(block)
    }

    private fun load() {
        viewModelScope.launch {
            _state.update {
                it.copy(
                    npcSetting = repo.loadSetting()
                )
            }
        }
    }
    fun save(block:()-> Unit) {
        var npcSetting = this.state.value.npcSetting
        if(npcSetting.tcpPort.isBlank()){
            npcSetting = npcSetting.copy(tcpPort = "1881")
        }

        if(npcSetting.host.isBlank()){
            _state.update { it.copy(error = "服务器不能为空") }
            return
        }
        if(npcSetting.key.isBlank()){
            _state.update { it.copy(error = "秘钥不能为空") }
            return
        }
        if(npcSetting.tcpPort.toIntOrNull() !in 1..65535) {
            _state.update { it.copy(error = "端口必须是 1~65535 之间的整数") }
            return
        }
        _state.update { it.copy(error = null) }
        viewModelScope.launch {
            repo.saveSetting(npcSetting)
            repo.saveSet(true)
            repo.setOpened(true)
            block()
        }
    }
}