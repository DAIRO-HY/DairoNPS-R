package cn.dairo.npc.ui.theme

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.unit.sp
import cn.dairo.npc.extension.AppColors
import cn.dairo.npc.extension.LocalAppColors

private val LightAppColors = AppColors(
    bg = Color(0xFFF3F6FB),
    card = Color(0xFFFFFFFF),
    field = Color(0xFFF8FAFC),
    line = Color(0xFFDFE6F0),
    gridLine = Color(0xFFE6ECF4),
    text = Color(0xFF0F172A),
    muted = Color(0xFF56657B),
    cyan = Color(0xFF0E7490),
    purple = Color(0xFF6D28D9),
    green = Color(0xFF047857),
    red = Color(0xFFDC2626),
    blue = Color(0xFF2563EB),
)

private val DarkAppColors = AppColors(
    bg = Color(0xFF070D18),
    card = Color(0xFF0D1829),
    field = Color(0xFF0A1424),
    line = Color(0xFF1C2C45),
    gridLine = Color(0xFF16263D),
    text = Color(0xFFE6EDF7),
    muted = Color(0xFF93A4BD),
    cyan = Color(0xFF22D3EE),
    purple = Color(0xFFA78BFA),
    green = Color(0xFF34D399),
    red = Color(0xFFF87171),
    blue = Color(0xFF3B82F6),
)

/**
 * App主题：跟随系统深色/浅色模式
 */
@Composable
fun AppTheme(
    darkTheme: Boolean = isSystemInDarkTheme(),
    content: @Composable () -> Unit
) {
    val c = if (darkTheme) DarkAppColors else LightAppColors

    //Material控件(输入框光标、选中文字等)也用同一套颜色
    val scheme = if (darkTheme) {
        darkColorScheme(
            primary = c.blue, onPrimary = Color.White,
            background = c.bg, onBackground = c.text,
            surface = c.card, onSurface = c.text,
            surfaceVariant = c.field, onSurfaceVariant = c.muted,
            outline = c.line, error = c.red,
        )
    } else {
        lightColorScheme(
            primary = c.blue, onPrimary = Color.White,
            background = c.bg, onBackground = c.text,
            surface = c.card, onSurface = c.text,
            surfaceVariant = c.field, onSurfaceVariant = c.muted,
            outline = c.line, error = c.red,
        )
    }
    CompositionLocalProvider(LocalAppColors provides c) {
        MaterialTheme(
            colorScheme = scheme,
            typography = Typography(
                bodyLarge = TextStyle(fontSize = 15.sp),
                bodyMedium = TextStyle(fontSize = 14.sp),
                bodySmall = TextStyle(fontSize = 12.sp),
                titleLarge = TextStyle(fontSize = 18.sp),
                labelLarge = TextStyle(fontSize = 16.sp),
            ),
            content = content
        )
    }
}
