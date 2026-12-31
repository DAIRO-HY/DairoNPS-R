package cn.dairo.npc.page.setting

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.Key
import androidx.compose.material.icons.outlined.Numbers
import androidx.compose.material.icons.outlined.Storage
import androidx.compose.material.icons.outlined.Visibility
import androidx.compose.material.icons.outlined.VisibilityOff
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.viewmodel.compose.viewModel
import androidx.navigation.NavController
import cn.dairo.npc.NPCRustBridge
import cn.dairo.npc.extension.appColors
import cn.dairo.npc.extension.relaunch
import cn.dairo.npc.ui.theme.CardView
import cn.dairo.npc.ui.theme.LogoMark
import cn.dairo.npc.ui.theme.gridBackground

@Composable
fun NpcConfigPage(
    navController: NavController,
    vm: SettingViewModel = viewModel()
) {
    val state by vm.state.collectAsState()
    val c = MaterialTheme.appColors
    val version = remember { NPCRustBridge.getInfo().version }
    var showKey by rememberSaveable { mutableStateOf(false) }
    Box(
        modifier = Modifier
            .fillMaxSize()
            .gridBackground()
            .statusBarsPadding()
            .navigationBarsPadding()
            .imePadding(),
        contentAlignment = Alignment.TopCenter
    ) {
        Column(
            modifier = Modifier
                .verticalScroll(rememberScrollState())
                .widthIn(max = 420.dp)
                .padding(start = 20.dp, end = 20.dp, top = 48.dp, bottom = 32.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(28.dp)
        ) {
            Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(14.dp)) {
                LogoMark(
                    size = 76.dp,
                    radius = 20.dp,
                    modifier = Modifier.shadow(24.dp, RoundedCornerShape(20.dp), ambientColor = c.blue, spotColor = c.blue)
                )
                Text(
                    "连接到 DairoNPS 服务端",
                    fontSize = 24.sp,
                    fontWeight = FontWeight.Bold,
                    color = c.text,
                    modifier = Modifier.padding(top = 4.dp)
                )
                Text(
                    "填写服务端地址和连接秘钥。秘钥在服务端后台的“客户端”页面里查看。",
                    fontSize = 14.sp,
                    lineHeight = 22.sp,
                    color = c.muted,
                    textAlign = TextAlign.Center
                )
            }
            CardView(spacing = 16.dp, padding = 20.dp) {
                TextEditBox(
                    label = "服务器",
                    value = state.npcSetting.host,
                    placeholder = "例如 nps.example.com",
                    icon = Icons.Outlined.Storage,
                    keyboardType = KeyboardType.Uri,
                    onValueChange = { host ->
                        vm.update { it.copy(npcSetting = it.npcSetting.copy(host = host)) }
                    },
                )
                TextEditBox(
                    label = "端口",
                    value = state.npcSetting.tcpPort,
                    placeholder = "默认 1881",
                    icon = Icons.Outlined.Numbers,
                    keyboardType = KeyboardType.Number,
                    onValueChange = { tcpPort ->
                        vm.update { it.copy(npcSetting = it.npcSetting.copy(tcpPort = tcpPort)) }
                    },
                )
                TextEditBox(
                    label = "秘钥",
                    value = state.npcSetting.key,
                    placeholder = "请输入秘钥",
                    icon = Icons.Outlined.Key,
                    keyboardType = KeyboardType.Password,
                    hidden = !showKey,
                    trailing = {
                        IconButton(onClick = { showKey = !showKey }, modifier = Modifier.size(40.dp)) {
                            Icon(
                                if (showKey) Icons.Outlined.VisibilityOff else Icons.Outlined.Visibility,
                                contentDescription = if (showKey) "隐藏秘钥" else "显示秘钥",
                                tint = c.muted,
                                modifier = Modifier.size(18.dp)
                            )
                        }
                    },
                    onValueChange = { key ->
                        vm.update { it.copy(npcSetting = it.npcSetting.copy(key = key)) }
                    },
                )
                state.error?.let { error ->
                    val shape = RoundedCornerShape(10.dp)
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clip(shape)
                            .background(c.red.copy(alpha = 0.08f))
                            .border(1.dp, c.red, shape)
                            .padding(horizontal = 12.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Icon(Icons.Outlined.ErrorOutline, contentDescription = null, tint = c.red, modifier = Modifier.size(16.dp))
                        Spacer(Modifier.width(8.dp))
                        Text(error, fontSize = 13.sp, color = c.red)
                    }
                }
                Button(
                    onClick = {
                        vm.save {
                            navController.relaunch("home")
                        }
                    },
                    modifier = Modifier
                        .padding(top = 4.dp)
                        .fillMaxWidth()
                        .height(50.dp),
                    colors = ButtonDefaults.buttonColors(containerColor = c.blue, contentColor = Color.White),
                    shape = RoundedCornerShape(12.dp)
                ) {
                    Text("保存并连接", fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
                }
            }
            Text("通信全程加密 · DairoNPC $version", fontSize = 12.sp, color = c.muted)
        }
    }
}


/**
 * 文本输入框
 */
@Composable
private fun TextEditBox(
    label: String,
    value: String,
    placeholder: String,
    icon: ImageVector,
    keyboardType: KeyboardType,
    hidden: Boolean = false,
    trailing: (@Composable () -> Unit)? = null,
    onValueChange: (String) -> Unit,
) {
    val c = MaterialTheme.appColors
    val shape = RoundedCornerShape(12.dp)
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(label, fontSize = 13.sp, fontWeight = FontWeight.Medium, color = c.muted)
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 50.dp)
                .clip(shape)
                .background(c.field)
                .border(1.dp, c.line, shape)
                .padding(start = 14.dp, end = if (trailing == null) 14.dp else 4.dp),
            verticalAlignment = Alignment.CenterVertically
        ) {
            Icon(icon, contentDescription = null, tint = c.muted, modifier = Modifier.size(18.dp))
            Spacer(Modifier.width(10.dp))
            Box(modifier = Modifier.weight(1f), contentAlignment = Alignment.CenterStart) {
                if (value.isEmpty()) {
                    Text(placeholder, fontSize = 15.sp, color = c.muted.copy(alpha = 0.8f))
                }
                BasicTextField(
                    modifier = Modifier
                        .fillMaxWidth()
                        .semantics { contentDescription = label },
                    value = value,
                    onValueChange = onValueChange,
                    singleLine = true,
                    textStyle = TextStyle(fontSize = 15.sp, color = c.text),
                    cursorBrush = SolidColor(c.blue),
                    keyboardOptions = KeyboardOptions(keyboardType = keyboardType, autoCorrectEnabled = false),
                    visualTransformation = if (hidden) PasswordVisualTransformation() else VisualTransformation.None,
                )
            }
            trailing?.invoke()
        }
    }
}
