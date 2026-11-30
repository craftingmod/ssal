package alyac.android.ssalsurface.ui.theme

import android.content.Context
import top.yukonga.miuix.kmp.theme.ColorSchemeMode

internal enum class ThemeAppearance(val storageValue: String) {
    SYSTEM("system"),
    LIGHT("light"),
    DARK("dark"),
    ;

    companion object {
        fun fromStorage(value: String?): ThemeAppearance = entries.firstOrNull { it.storageValue == value } ?: SYSTEM
    }
}

internal data class AppThemeConfig(
    val monetEnabled: Boolean = false,
    val appearance: ThemeAppearance = ThemeAppearance.SYSTEM,
) {
    fun toColorSchemeMode(): ColorSchemeMode = when (appearance) {
        ThemeAppearance.SYSTEM -> if (monetEnabled) ColorSchemeMode.MonetSystem else ColorSchemeMode.System
        ThemeAppearance.LIGHT -> if (monetEnabled) ColorSchemeMode.MonetLight else ColorSchemeMode.Light
        ThemeAppearance.DARK -> if (monetEnabled) ColorSchemeMode.MonetDark else ColorSchemeMode.Dark
    }
}

internal object ThemePreferences {
    private const val PREFS_NAME = "app_settings"
    private const val KEY_MONET = "theme_monet"
    private const val KEY_APPEARANCE = "theme_appearance"

    fun load(context: Context): AppThemeConfig {
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        return AppThemeConfig(
            monetEnabled = prefs.getBoolean(KEY_MONET, false),
            appearance = ThemeAppearance.fromStorage(prefs.getString(KEY_APPEARANCE, null)),
        )
    }

    fun save(context: Context, config: AppThemeConfig) {
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putBoolean(KEY_MONET, config.monetEnabled)
            .putString(KEY_APPEARANCE, config.appearance.storageValue)
            .apply()
    }
}
