package cn.dairo.npc

import android.os.Build

/**
 * 设备信息,连接服务端时上报,显示在服务端后台的客户端列表中
 * 只使用厂商、型号和系统版本,不需要任何权限
 */
object DeviceInfo {

    /**
     * 例如: Google Pixel 8 / Android 15
     */
    fun description(): String {
        val manufacturer = Build.MANUFACTURER.replaceFirstChar { it.uppercase() }
        val model = Build.MODEL

        //部分厂商的型号里已经带了厂商名,例如 Xiaomi 的 "Xiaomi 14",不再重复
        val name = if (model.startsWith(manufacturer, ignoreCase = true)) model else "$manufacturer $model"
        return "$name / Android ${Build.VERSION.RELEASE}"
    }
}
