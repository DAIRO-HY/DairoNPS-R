package cn.dairo.npc.page.home

import android.content.Context
import android.os.PowerManager
import android.provider.Settings
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ArrowDownward
import androidx.compose.material.icons.outlined.ArrowUpward
import androidx.compose.material.icons.outlined.Layers
import androidx.compose.material.icons.outlined.Link
import androidx.compose.material.icons.outlined.PowerSettingsNew
import androidx.compose.material.icons.outlined.Settings
import androidx.compose.material.icons.outlined.Visibility
import androidx.compose.material.icons.outlined.VisibilityOff
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.viewmodel.compose.viewModel
import androidx.navigation.NavController
import cn.dairo.npc.extension.appColors
import cn.dairo.npc.extension.readableSize
import cn.dairo.npc.extension.relaunch
import cn.dairo.npc.ui.theme.CardTitle
import cn.dairo.npc.ui.theme.CardView
import cn.dairo.npc.ui.theme.LogoMark
import cn.dairo.npc.ui.theme.MonoFont
import cn.dairo.npc.ui.theme.gridBackground
import cn.dairo.npc.ui.theme.splitSize

@Composable
fun HomePage(
    navController: NavController, vm: HomeViewModel = viewModel()
) {
    val lifecycleOwner = LocalLifecycleOwner.current
    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event ->
            when (event) {
                Lifecycle.Event.ON_PAUSE -> {
                    // 用户返回桌面
                    vm.cancelLoopGetStatus()
                }

                Lifecycle.Event.ON_RESUME -> {
                    vm.loopGetStatus()
                }

                else -> {}
            }
        }

        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
        }
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .gridBackground()
            .statusBarsPadding(),
        horizontalAlignment = Alignment.CenterHorizontally
    ) {
        TopBar(onSettingClick = {
            vm.onResetClick {
                navController.relaunch("setting")
            }
        })
        Column(
            modifier = Modifier
                .widthIn(max = 640.dp)
                .verticalScroll(rememberScrollState())
                .navigationBarsPadding()
                .padding(start = 16.dp, end = 16.dp, top = 4.dp, bottom = 32.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp)
        ) {
            StatusView(vm)
            SpeedView(vm)
            DataSizeView(vm)
            ConnectCountView(vm)
            InfoView(vm)
        }
    }
}

/**
 * 顶部栏
 */
@Composable
private fun TopBar(onSettingClick: () -> Unit) {
    val c = MaterialTheme.appColors
    Row(
        modifier = Modifier
            .widthIn(max = 640.dp)
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically
    ) {
        LogoMark(size = 34.dp, radius = 9.dp)
        Spacer(Modifier.width(10.dp))
        Text("DairoNPC", fontSize = 18.sp, fontWeight = FontWeight.Bold, color = c.text, modifier = Modifier.weight(1f))
        IconButton(
            onClick = onSettingClick,
            modifier = Modifier
                .size(44.dp)
                .clip(RoundedCornerShape(12.dp))
                .background(c.card)
                .border(1.dp, c.line, RoundedCornerShape(12.dp))
        ) {
            Icon(Icons.Outlined.Settings, contentDescription = "设置", tint = c.muted)
        }
    }
}

/**
 * 连接状态
 */
@Composable
private fun StatusView(vm: HomeViewModel) {
    val state by vm.state.collectAsState()
    val c = MaterialTheme.appColors
    val connMsg = state.npcStatus.connectMsg
    val (color, label, message) = when (state.connState) {
        ConnState.CONNECTED -> Triple(c.green, "已连接", connMsg.ifEmpty { "与服务端通信正常" })
        ConnState.DISCONNECTED -> Triple(c.red, "未连接", connMsg.ifEmpty { "正在尝试连接服务端" })
        ConnState.STOPPED -> Triple(c.muted, "未启动", "点击下方按钮启动连接")
    }
    CardView(spacing = 18.dp, padding = 20.dp) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            StatusRing(color = color, breathing = state.connState == ConnState.CONNECTED)
            Spacer(Modifier.width(18.dp))
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Box(
                        Modifier
                            .size(9.dp)
                            .clip(CircleShape)
                            .background(color)
                    )
                    Spacer(Modifier.width(8.dp))
                    Text(label, fontSize = 24.sp, fontWeight = FontWeight.Bold, color = color)
                }
                Text(message, fontSize = 13.sp, color = c.muted, maxLines = 2, overflow = TextOverflow.Ellipsis)
                Text(
                    "${state.npcSetting.host}:${state.npcSetting.tcpPort}",
                    fontSize = 13.sp,
                    fontFamily = MonoFont,
                    color = c.text,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
            }
        }
        val shape = RoundedCornerShape(12.dp)
        if (state.isOpened) {
            OutlinedButton(
                onClick = vm::onOpenNpcClick,
                modifier = Modifier
                    .fillMaxWidth()
                    .height(48.dp),
                shape = shape,
                border = androidx.compose.foundation.BorderStroke(1.dp, c.red),
                colors = ButtonDefaults.outlinedButtonColors(contentColor = c.red)
            ) {
                ButtonContent("断开连接")
            }
        } else {
            Button(
                onClick = vm::onOpenNpcClick,
                modifier = Modifier
                    .fillMaxWidth()
                    .height(48.dp),
                shape = shape,
                colors = ButtonDefaults.buttonColors(containerColor = c.blue, contentColor = Color.White)
            ) {
                ButtonContent("启动连接")
            }
        }
    }
}

@Composable
private fun RowScope.ButtonContent(text: String) {
    Icon(Icons.Outlined.PowerSettingsNew, contentDescription = null, modifier = Modifier.size(18.dp))
    Spacer(Modifier.width(8.dp))
    Text(text, fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
}

/**
 * LOGO外面的状态光环，已连接时有呼吸动画
 */
@Composable
private fun StatusRing(color: Color, breathing: Boolean) {
    val context = LocalContext.current

    //系统关闭了动画或者开了省电模式时不播放
    val allowAnimation = remember {
        val scale = Settings.Global.getFloat(context.contentResolver, Settings.Global.ANIMATOR_DURATION_SCALE, 1f)
        val power = context.getSystemService(Context.POWER_SERVICE) as PowerManager
        scale > 0f && !power.isPowerSaveMode
    }
    Box(
        modifier = Modifier
            .size(88.dp)
            .clearAndSetSemantics { },
        contentAlignment = Alignment.Center
    ) {
        if (breathing && allowAnimation) {
            val transition = rememberInfiniteTransition(label = "breathe")
            val progress by transition.animateFloat(
                initialValue = 0f,
                targetValue = 1f,
                animationSpec = infiniteRepeatable(tween(2400, easing = LinearEasing), RepeatMode.Restart),
                label = "progress"
            )
            Box(
                Modifier
                    .fillMaxSize()
                    .graphicsLayer {
                        val eased = 1f - (1f - progress) * (1f - progress)
                        scaleX = 1f + 0.22f * eased
                        scaleY = 1f + 0.22f * eased
                        alpha = 0.7f * (1f - eased)
                    }
                    .border(2.dp, color, CircleShape)
            )
        }
        Box(
            Modifier
                .fillMaxSize()
                .clip(CircleShape)
                .background(color.copy(alpha = 0.14f))
                .border(2.dp, color, CircleShape)
        )
        LogoMark(size = 56.dp, radius = 16.dp)
    }
}

/**
 * 实时网速
 */
@Composable
private fun SpeedView(vm: HomeViewModel) {
    val state by vm.state.collectAsState()
    val c = MaterialTheme.appColors
    CardView {
        CardTitle("实时网速") {
            Legend(c.purple, "上行")
            Spacer(Modifier.width(12.dp))
            Legend(c.cyan, "下行")
        }
        Row {
            SpeedValue(Icons.Outlined.ArrowUpward, c.purple, "上行", state.upSpeed, Modifier.weight(1f))
            Spacer(Modifier.width(12.dp))
            SpeedValue(Icons.Outlined.ArrowDownward, c.cyan, "下行", state.downSpeed, Modifier.weight(1f))
        }
        SpeedChart(
            upList = state.upSpeedHistory,
            downList = state.downSpeedHistory,
            modifier = Modifier
                .fillMaxWidth()
                .height(96.dp)
        )
        Row(modifier = Modifier.fillMaxWidth()) {
            Text("60 秒前", fontSize = 11.sp, fontFamily = MonoFont, color = c.muted, modifier = Modifier.weight(1f))
            Text("现在", fontSize = 11.sp, fontFamily = MonoFont, color = c.muted)
        }
    }
}

@Composable
private fun Legend(color: Color, text: String) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Box(
            Modifier
                .size(8.dp)
                .clip(RoundedCornerShape(2.dp))
                .background(color)
        )
        Spacer(Modifier.width(5.dp))
        Text(text, fontSize = 12.sp, color = MaterialTheme.appColors.muted)
    }
}

@Composable
private fun SpeedValue(icon: ImageVector, color: Color, title: String, speed: Long, modifier: Modifier) {
    val c = MaterialTheme.appColors
    val (num, unit) = splitSize(speed.readableSize)
    Column(modifier = modifier, verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Icon(icon, contentDescription = null, tint = color, modifier = Modifier.size(14.dp))
            Spacer(Modifier.width(4.dp))
            Text(title, fontSize = 12.sp, color = c.muted)
        }
        Row(verticalAlignment = Alignment.Bottom) {
            Text(num, fontSize = 20.sp, fontWeight = FontWeight.SemiBold, fontFamily = MonoFont, color = c.text)
            Spacer(Modifier.width(4.dp))
            Text("$unit/s", fontSize = 12.sp, fontFamily = MonoFont, color = c.muted, modifier = Modifier.padding(bottom = 2.dp))
        }
    }
}

/**
 * 最近60秒网速曲线
 */
@Composable
private fun SpeedChart(upList: List<Float>, downList: List<Float>, modifier: Modifier) {
    val c = MaterialTheme.appColors
    Canvas(modifier = modifier.clearAndSetSemantics { }) {
        val maxValue = maxOf(upList.maxOrNull() ?: 0f, downList.maxOrNull() ?: 0f, 1f) * 1.1f
        listOf(0f, 0.5f, 1f).forEach {
            val y = 4.dp.toPx() + (size.height - 8.dp.toPx()) * it
            drawLine(c.gridLine, Offset(0f, y), Offset(size.width, y), 1.dp.toPx())
        }
        fun linePath(list: List<Float>): Path = Path().apply {
            list.forEachIndexed { i, v ->
                val x = size.width * i / (list.size - 1).coerceAtLeast(1)
                val y = size.height - 1f - (size.height - 6.dp.toPx()) * (v / maxValue)
                if (i == 0) moveTo(x, y) else lineTo(x, y)
            }
        }
        fun drawSeries(list: List<Float>, color: Color, fillAlpha: Float) {
            val line = linePath(list)
            val area = Path().apply {
                addPath(line)
                lineTo(size.width, size.height)
                lineTo(0f, size.height)
                close()
            }
            drawPath(area, Brush.verticalGradient(listOf(color.copy(alpha = fillAlpha), color.copy(alpha = 0f))))
            drawPath(line, color, style = Stroke(width = 2.dp.toPx(), join = StrokeJoin.Round))
        }
        drawSeries(upList, c.purple, 0.3f)
        drawSeries(downList, c.cyan, 0.28f)
    }
}

/**
 * 累计流量
 */
@Composable
private fun DataSizeView(vm: HomeViewModel) {
    val state by vm.state.collectAsState()
    val c = MaterialTheme.appColors
    CardView {
        CardTitle("累计流量")
        Row {
            StatTile(Icons.Outlined.ArrowUpward, c.purple, "上行", state.npcStatus.upLen.readableSize, Modifier.weight(1f))
            Spacer(Modifier.width(10.dp))
            StatTile(Icons.Outlined.ArrowDownward, c.cyan, "下行", state.npcStatus.downLen.readableSize, Modifier.weight(1f))
        }
    }
}

/**
 * 桥接连接池数量信息
 */
@Composable
private fun ConnectCountView(vm: HomeViewModel) {
    val state by vm.state.collectAsState()
    val c = MaterialTheme.appColors
    CardView {
        CardTitle("连接")
        Row {
            StatTile(Icons.Outlined.Link, c.blue, "桥接数", state.npcStatus.bridgeCount.toString(), Modifier.weight(1f))
            Spacer(Modifier.width(10.dp))
            StatTile(Icons.Outlined.Layers, c.blue, "连接池", state.npcStatus.poolCount.toString(), Modifier.weight(1f))
        }
    }
}

/**
 * 数字小格
 */
@Composable
private fun StatTile(icon: ImageVector, color: Color, title: String, text: String, modifier: Modifier) {
    val c = MaterialTheme.appColors
    val (num, unit) = splitSize(text)
    val shape = RoundedCornerShape(14.dp)
    Column(
        modifier = modifier
            .clip(shape)
            .background(c.field)
            .border(1.dp, c.line, shape)
            .padding(14.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp)
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Icon(icon, contentDescription = null, tint = color, modifier = Modifier.size(16.dp))
            Spacer(Modifier.width(6.dp))
            Text(title, fontSize = 13.sp, color = c.muted)
        }
        Row(verticalAlignment = Alignment.Bottom) {
            Text(num, fontSize = 22.sp, fontWeight = FontWeight.SemiBold, fontFamily = MonoFont, color = c.text, maxLines = 1)
            if (unit.isNotEmpty()) {
                Spacer(Modifier.width(5.dp))
                Text(unit, fontSize = 12.sp, fontFamily = MonoFont, color = c.muted, modifier = Modifier.padding(bottom = 3.dp))
            }
        }
    }
}

/**
 * 客户端信息
 */
@Composable
private fun InfoView(vm: HomeViewModel) {
    val state by vm.state.collectAsState()
    val c = MaterialTheme.appColors
    var showKey by rememberSaveable { mutableStateOf(false) }
    CardView(spacing = 10.dp) {
        CardTitle("客户端信息")
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            InfoRow("NPC 版本", state.npcInfo.version)
            InfoRow("客户端 ID", state.npcStatus.clientId.toString())
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 28.dp),
                verticalAlignment = Alignment.CenterVertically
            ) {
                Text("连接秘钥", fontSize = 14.sp, color = c.muted)
                Spacer(Modifier.width(12.dp))
                Text(
                    if (showKey) state.npcSetting.key else "••••••••••••",
                    fontSize = 14.sp,
                    fontFamily = MonoFont,
                    color = c.text,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                    textAlign = androidx.compose.ui.text.style.TextAlign.End
                )
                IconButton(onClick = { showKey = !showKey }, modifier = Modifier.size(36.dp)) {
                    Icon(
                        if (showKey) Icons.Outlined.VisibilityOff else Icons.Outlined.Visibility,
                        contentDescription = if (showKey) "隐藏秘钥" else "显示秘钥",
                        tint = c.muted,
                        modifier = Modifier.size(18.dp)
                    )
                }
            }
        }
    }
}

@Composable
private fun InfoRow(title: String, value: String) {
    val c = MaterialTheme.appColors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 28.dp),
        verticalAlignment = Alignment.CenterVertically
    ) {
        Text(title, fontSize = 14.sp, color = c.muted, modifier = Modifier.weight(1f))
        Text(value, fontSize = 14.sp, fontFamily = MonoFont, color = c.text)
    }
}
