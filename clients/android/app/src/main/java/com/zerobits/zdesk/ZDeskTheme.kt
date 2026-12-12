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
    primary = Color(0xFFA8B8FF),
    onPrimary = Color(0xFF14214B),
    primaryContainer = Color(0xFF283659),
    onPrimaryContainer = Color(0xFFDCE4FF),
    secondary = Color(0xFFC2C9DA),
    onSecondary = Color(0xFF181D29),
    secondaryContainer = Color(0xFF252C3C),
    onSecondaryContainer = Color(0xFFDDE3F1),
    background = Color(0xFF10121A),
    onBackground = Color(0xFFF4F5FA),
    surface = Color(0xFF10121A),
    surfaceContainerLowest = Color(0xFF0D0F15),
    surfaceContainerLow = Color(0xFF151821),
    surfaceContainer = Color(0xFF1B1F2B),
    surfaceContainerHigh = Color(0xFF222837),
    surfaceContainerHighest = Color(0xFF2B3245),
    onSurface = Color(0xFFF4F5FA),
    onSurfaceVariant = Color(0xFFB3BACC),
    outline = Color(0xFF848DA3),
    outlineVariant = Color(0xFF303746),
    error = Color(0xFFFFA8A6),
    onError = Color(0xFF450D10),
    errorContainer = Color(0xFF422327),
    onErrorContainer = Color(0xFFFFDAD8),
)

private val lightColors = lightColorScheme(
    primary = Color(0xFF334CA9),
    onPrimary = Color.White,
    primaryContainer = Color(0xFFDEE6FF),
    onPrimaryContainer = Color(0xFF142455),
    secondary = Color(0xFF505A73),
    onSecondary = Color.White,
    secondaryContainer = Color(0xFFE4E9F5),
    onSecondaryContainer = Color(0xFF233049),
    background = Color(0xFFF8F9FC),
    onBackground = Color(0xFF161B29),
    surface = Color(0xFFF8F9FC),
    surfaceContainerLowest = Color.White,
    surfaceContainerLow = Color(0xFFF1F3F8),
    surfaceContainer = Color(0xFFECF0F7),
    surfaceContainerHigh = Color(0xFFE4EAF5),
    surfaceContainerHighest = Color(0xFFDAE3F2),
    onSurface = Color(0xFF161B29),
    onSurfaceVariant = Color(0xFF4B5467),
    outline = Color(0xFF68758B),
    outlineVariant = Color(0xFFCCD4E2),
    error = Color(0xFF9E272C),
    onError = Color.White,
    errorContainer = Color(0xFFFCE1E2),
    onErrorContainer = Color(0xFF551118),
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
