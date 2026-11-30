package alyac.android.ssalsurface.ui.theme

import org.junit.Assert.assertEquals
import org.junit.Test
import top.yukonga.miuix.kmp.theme.ColorSchemeMode

class ThemePreferencesTest {
    @Test
    fun colorSchemeModeMapsMonetAndAppearance() {
        assertEquals(
            ColorSchemeMode.System,
            AppThemeConfig(monetEnabled = false, appearance = ThemeAppearance.SYSTEM).toColorSchemeMode(),
        )
        assertEquals(
            ColorSchemeMode.Light,
            AppThemeConfig(monetEnabled = false, appearance = ThemeAppearance.LIGHT).toColorSchemeMode(),
        )
        assertEquals(
            ColorSchemeMode.Dark,
            AppThemeConfig(monetEnabled = false, appearance = ThemeAppearance.DARK).toColorSchemeMode(),
        )
        assertEquals(
            ColorSchemeMode.MonetSystem,
            AppThemeConfig(monetEnabled = true, appearance = ThemeAppearance.SYSTEM).toColorSchemeMode(),
        )
        assertEquals(
            ColorSchemeMode.MonetLight,
            AppThemeConfig(monetEnabled = true, appearance = ThemeAppearance.LIGHT).toColorSchemeMode(),
        )
        assertEquals(
            ColorSchemeMode.MonetDark,
            AppThemeConfig(monetEnabled = true, appearance = ThemeAppearance.DARK).toColorSchemeMode(),
        )
    }

    @Test
    fun appearanceFromStorageDefaultsToSystem() {
        assertEquals(ThemeAppearance.SYSTEM, ThemeAppearance.fromStorage(null))
        assertEquals(ThemeAppearance.SYSTEM, ThemeAppearance.fromStorage("unknown"))
        assertEquals(ThemeAppearance.LIGHT, ThemeAppearance.fromStorage("light"))
        assertEquals(ThemeAppearance.DARK, ThemeAppearance.fromStorage("dark"))
    }
}
