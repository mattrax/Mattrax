package app.mattrax.mdm

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color

private val LightColors = lightColorScheme(
    primary = Color(0xFF3F4EA8),
    onPrimary = Color.White,
    secondary = Color(0xFF58617A),
    background = Color(0xFFF8F7FF),
    surface = Color(0xFFF8F7FF),
    error = Color(0xFFBA1A1A),
)

private val DarkColors = darkColorScheme(
    primary = Color(0xFFBAC3FF),
    secondary = Color(0xFFC0C6DD),
    background = Color(0xFF121318),
    surface = Color(0xFF121318),
)

@Composable
fun MattraxTheme(content: @Composable () -> Unit) {
    MaterialTheme(
        colorScheme = if (isSystemInDarkTheme()) DarkColors else LightColors,
        content = content,
    )
}
