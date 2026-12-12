package com.glossgraph.android.ui.theme

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import com.glossgraph.android.core.AnnotationColor

object GlossColors {
    val SurfaceCanvas = Color(0xFF16171A)
    val SurfacePrimary = Color(0xFF1D1F23)
    val SurfaceSecondary = Color(0xFF212429)
    val SurfaceElevated = Color(0xFF25282E)
    val SurfaceHover = Color(0xFF2E323A)
    val BorderSubtle = Color(0x12FFFFFF)
    val BorderStrong = Color(0x24FFFFFF)

    val TextPrimary = Color(0xFFECEEF2)
    val TextSecondary = Color(0xFF9CA3AF)
    val TextTertiary = Color(0xFF6B7280)

    val Accent = Color(0xFF0A84FF)
    val AccentSoft = Color(0x2A0A84FF)
    val EdgeStroke = Color(0xFF70809A)
    val Danger = Color(0xFFE55353)
    val PaperBg = Color(0xFFFFFFFF)

    fun annotationStroke(color: AnnotationColor): Color = Color(color.argbHex)
    fun annotationFill(color: AnnotationColor): Color = Color(color.argbHex).copy(alpha = 0.27f)
}

private val GlossDarkColorScheme = darkColorScheme(
    primary = GlossColors.Accent,
    onPrimary = Color.White,
    background = GlossColors.SurfaceCanvas,
    onBackground = GlossColors.TextPrimary,
    surface = GlossColors.SurfacePrimary,
    onSurface = GlossColors.TextPrimary,
    surfaceVariant = GlossColors.SurfaceElevated,
    onSurfaceVariant = GlossColors.TextSecondary,
    outline = GlossColors.BorderStrong,
    error = GlossColors.Danger
)

@Composable
fun GlossGraphTheme(content: @Composable () -> Unit) {
    MaterialTheme(
        colorScheme = GlossDarkColorScheme,
        content = content
    )
}
