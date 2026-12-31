package cn.dairo.npc.extension

import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color

/**
 * App配色，和后台网站同一套颜色，深色/浅色各一套
 */
@Immutable
data class AppColors(
    val bg: Color,
    val card: Color,
    val field: Color,
    val line: Color,
    val gridLine: Color,
    val text: Color,
    val muted: Color,

    //下行
    val cyan: Color,

    //上行
    val purple: Color,
    val green: Color,
    val red: Color,
    val blue: Color,

    //LOGO底色
    val brand: Color = Color(0xFF003D6E),
)

val LocalAppColors = staticCompositionLocalOf<AppColors> {
    error("AppColors not provided")
}

val MaterialTheme.appColors: AppColors
    @Composable
    get() = LocalAppColors.current
