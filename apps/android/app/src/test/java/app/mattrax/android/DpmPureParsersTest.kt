package app.mattrax.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class DpmPureParsersTest {
    @Test
    fun splitsPermissionEntries() {
        assertEquals("com.example.app" to "android.permission.CAMERA", DpmPureParsers.splitPackagePermission("com.example.app:android.permission.CAMERA"))
        assertEquals("com.example.app" to "android.permission.CAMERA", DpmPureParsers.splitPackagePermission("com.example.app.android.permission.CAMERA"))
        assertEquals("com.example.app" to "android.permission.CAMERA", DpmPureParsers.splitPackagePermission("com.example.app|android.permission.CAMERA"))
        assertEquals("com.example.app" to "com.example.app.permission.CUSTOM", DpmPureParsers.splitPackagePermission("com.example.app.permission.CUSTOM"))
        assertNull(DpmPureParsers.splitPackagePermission("not valid"))
    }

    @Test
    fun splitsPackageKeys() {
        assertEquals("com.example.app" to "feature", DpmPureParsers.splitPackageKey("com.example.app:feature"))
        assertEquals("com.example.app" to "feature", DpmPureParsers.splitPackageKey("com.example.app.feature"))
        assertNull(DpmPureParsers.splitPackageKey("feature"))
    }

    @Test
    fun validatesPackagesAndWifiSecurity() {
        assertTrue(DpmPureParsers.validPackageName("com.example.app"))
        assertTrue(!DpmPureParsers.validPackageName("notapackage"))
        assertEquals("wpa2", DpmPureParsers.normalizeWifiSecurity("WPA2-PSK"))
        assertEquals("wpa3", DpmPureParsers.normalizeWifiSecurity("WPA3_SAE"))
        assertEquals("open", DpmPureParsers.normalizeWifiSecurity("OPEN"))
        assertNull(DpmPureParsers.normalizeWifiSecurity("unknown"))
        assertEquals("wep", DpmPureParsers.normalizeWifiSecurity("WEP"))
    }

    @Test
    fun parsesTimesAndMonthDays() {
        assertEquals(90, DpmPureParsers.parseTimeOfDay("01:30"))
        assertNull(DpmPureParsers.parseTimeOfDay("24:00"))
        assertNotNull(DpmPureParsers.parseMonthDay("12-24"))
        assertNotNull(DpmPureParsers.parseMonthDay("2026-01-02"))
        assertNull(DpmPureParsers.parseMonthDay("13-40"))
    }

    @Test
    fun mapsPasswordQualityAndKeyguardFeatures() {
        assertNotNull(DpmPureParsers.passwordQuality("COMPLEX"))
        assertNull(DpmPureParsers.passwordQuality("MADE_UP"))
        assertNotNull(DpmPureParsers.keyguardFeatureMask(listOf("fingerprint", "secure_camera")))
        assertNotNull(DpmPureParsers.keyguardFeatureMask(listOf("keyguard_disable_widgets_all")))
        assertNull(DpmPureParsers.keyguardFeatureMask(listOf("unknown_feature")))
    }
}
