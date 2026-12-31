package cn.dairo.npc.ui.theme

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import cn.dairo.npc.R
import cn.dairo.npc.extension.appColors

/**
 * 等宽数字字体
 */
val MonoFont = FontFamily.Monospace

/**
 * 页面背景：底色+淡网格
 */
@Composable
fun Modifier.gridBackground(): Modifier {
    val c = MaterialTheme.appColors
    val lineColor = c.blue.copy(alpha = 0.06f)
    return this
        .background(c.bg)
        .drawBehind {
            val step = 32.dp.toPx()
            var x = 0f
            while (x <= size.width) {
                drawLine(lineColor, Offset(x, 0f), Offset(x, size.height), 1f)
                x += step
            }
            var y = 0f
            while (y <= size.height) {
                drawLine(lineColor, Offset(0f, y), Offset(size.width, y), 1f)
                y += step
            }
        }
}

/**
 * LOGO：深蓝底+白色盾牌
 */
@Composable
fun LogoMark(size: Dp, radius: Dp, modifier: Modifier = Modifier) {
    Image(
        painter = painterResource(R.drawable.logo_xs),
        contentDescription = null,
        modifier = modifier
            .size(size)
            .clip(RoundedCornerShape(radius))
    )
}

/**
 * 卡片容器
 */
@Composable
fun CardView(
    modifier: Modifier = Modifier,
    spacing: Dp = 14.dp,
    padding: Dp = 18.dp,
    content: @Composable ColumnScope.() -> Unit
) {
    val c = MaterialTheme.appColors
    val shape = RoundedCornerShape(18.dp)
    Column(
        modifier = modifier
            .fillMaxWidth()
            .clip(shape)
            .background(c.card)
            .border(1.dp, c.line, shape)
            .padding(padding),
        verticalArrangement = Arrangement.spacedBy(spacing),
        content = content
    )
}

/**
 * 卡片标题
 */
@Composable
fun CardTitle(title: String, trailing: @Composable RowScope.() -> Unit = {}) {
    Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text(
            title,
            fontSize = 15.sp,
            fontWeight = FontWeight.SemiBold,
            color = MaterialTheme.appColors.text,
            modifier = Modifier.weight(1f)
        )
        trailing()
    }
}

/**
 * 把"1.24MB"这样的字符串拆成数字和单位
 */
fun splitSize(text: String): Pair<String, String> {
    val idx = text.indexOfFirst { !(it.isDigit() || it == '.') }.let { if (it < 0) text.length else it }
    return text.substring(0, idx) to text.substring(idx)
}
