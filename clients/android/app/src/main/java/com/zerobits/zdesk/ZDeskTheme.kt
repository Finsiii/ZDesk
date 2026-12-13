package com.zerobits.zdesk

import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.ExperimentalTextApi
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontVariation
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private val darkColors = darkColorScheme(
    primary = Color(0xFFF5F5F5),
    onPrimary = Color(0xFF111111),
    primaryContainer = Color(0xFF303030),
    onPrimaryContainer = Color(0xFFF5F5F5),
    inversePrimary = Color(0xFF333333),
    secondary = Color(0xFFC6C6C6),
    onSecondary = Color(0xFF1B1B1B),
    secondaryContainer = Color(0xFF262626),
    onSecondaryContainer = Color(0xFFE5E5E5),
    tertiary = Color(0xFFD4D4D4),
    onTertiary = Color(0xFF1B1B1B),
    tertiaryContainer = Color(0xFF303030),
    onTertiaryContainer = Color(0xFFF5F5F5),
    background = Color(0xFF101010),
    onBackground = Color(0xFFF5F5F5),
    surface = Color(0xFF101010),
    surfaceTint = Color(0xFFF5F5F5),
    surfaceDim = Color(0xFF101010),
    surfaceBright = Color(0xFF383838),
    surfaceContainerLowest = Color(0xFF0B0B0B),
    surfaceContainerLow = Color(0xFF171717),
    surfaceContainer = Color(0xFF1D1D1D),
    surfaceContainerHigh = Color(0xFF252525),
    surfaceContainerHighest = Color(0xFF303030),
    surfaceVariant = Color(0xFF303030),
    onSurface = Color(0xFFF5F5F5),
    onSurfaceVariant = Color(0xFFBDBDBD),
    inverseSurface = Color(0xFFEEEEEE),
    inverseOnSurface = Color(0xFF202020),
    outline = Color(0xFF8E8E8E),
    outlineVariant = Color(0xFF363636),
    error = Color(0xFFFFFFFF),
    onError = Color(0xFF101010),
    errorContainer = Color(0xFF353535),
    onErrorContainer = Color(0xFFFFFFFF),
)

private val lightColors = lightColorScheme(
    primary = Color(0xFF202020),
    onPrimary = Color.White,
    primaryContainer = Color(0xFFE6E6E6),
    onPrimaryContainer = Color(0xFF111111),
    inversePrimary = Color(0xFFE5E5E5),
    secondary = Color(0xFF525252),
    onSecondary = Color.White,
    secondaryContainer = Color(0xFFECECEC),
    onSecondaryContainer = Color(0xFF262626),
    tertiary = Color(0xFF464646),
    onTertiary = Color.White,
    tertiaryContainer = Color(0xFFE6E6E6),
    onTertiaryContainer = Color(0xFF161616),
    background = Color(0xFFFAFAFA),
    onBackground = Color(0xFF171717),
    surface = Color(0xFFFAFAFA),
    surfaceTint = Color(0xFF202020),
    surfaceDim = Color(0xFFDADADA),
    surfaceBright = Color(0xFFFAFAFA),
    surfaceContainerLowest = Color.White,
    surfaceContainerLow = Color(0xFFF4F4F4),
    surfaceContainer = Color(0xFFEDEDED),
    surfaceContainerHigh = Color(0xFFE5E5E5),
    surfaceContainerHighest = Color(0xFFDBDBDB),
    surfaceVariant = Color(0xFFE5E5E5),
    onSurface = Color(0xFF171717),
    onSurfaceVariant = Color(0xFF515151),
    inverseSurface = Color(0xFF303030),
    inverseOnSurface = Color(0xFFF1F1F1),
    outline = Color(0xFF6E6E6E),
    outlineVariant = Color(0xFFC7C7C7),
    error = Color(0xFF151515),
    onError = Color.White,
    errorContainer = Color(0xFFDADADA),
    onErrorContainer = Color(0xFF0A0A0A),
)

@OptIn(ExperimentalTextApi::class)
private val interfaceFont = FontFamily(
    listOf(FontWeight.Normal, FontWeight.Medium, FontWeight.SemiBold, FontWeight.Bold).map { weight ->
        Font(
            R.font.instrument_sans,
            weight = weight,
            variationSettings = FontVariation.Settings(FontVariation.weight(weight.weight)),
        )
    },
)

private fun textStyle(
    size: Int,
    leading: Int,
    weight: FontWeight = FontWeight.Normal,
    tracking: Float = 0f,
) = TextStyle(
    fontFamily = interfaceFont,
    fontSize = size.sp,
    lineHeight = leading.sp,
    fontWeight = weight,
    letterSpacing = tracking.sp,
)

private val type = Typography(
    displayLarge = textStyle(44, 51, FontWeight.SemiBold, -1f),
    displayMedium = textStyle(38, 45, FontWeight.SemiBold, -0.85f),
    displaySmall = textStyle(34, 41, FontWeight.SemiBold, -0.7f),
    headlineLarge = textStyle(30, 36, FontWeight.SemiBold, -0.7f),
    headlineMedium = textStyle(26, 32, FontWeight.SemiBold, -0.45f),
    headlineSmall = textStyle(22, 28, FontWeight.SemiBold, -0.3f),
    titleLarge = textStyle(20, 25, FontWeight.SemiBold),
    titleMedium = textStyle(16, 22, FontWeight.Medium),
    titleSmall = textStyle(14, 19, FontWeight.SemiBold),
    bodyLarge = textStyle(16, 23),
    bodyMedium = textStyle(14, 20),
    bodySmall = textStyle(12, 17),
    labelLarge = textStyle(14, 19, FontWeight.SemiBold),
    labelMedium = textStyle(12, 16, FontWeight.Medium),
    labelSmall = textStyle(11, 15, FontWeight.Medium),
)

private val corners = Shapes(
    extraSmall = RoundedCornerShape(6.dp),
    small = RoundedCornerShape(8.dp),
    medium = RoundedCornerShape(10.dp),
    large = RoundedCornerShape(12.dp),
    extraLarge = RoundedCornerShape(18.dp),
)

@Composable
internal fun ZDeskTheme(dark: Boolean, content: @Composable () -> Unit) = MaterialTheme(
    colorScheme = if (dark) darkColors else lightColors,
    typography = type,
    shapes = corners,
    content = content,
)
