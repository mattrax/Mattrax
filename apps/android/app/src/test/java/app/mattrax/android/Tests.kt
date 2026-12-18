package app.mattrax.android
import java.io.ByteArrayOutputStream
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
class DnsMessageTest {
    @Test
    fun buildsAQueryWithQuestion() {
        val query = DnsMessage.buildQuery("androidenrollment.acme.example")
        assertTrue(query.size > 12)
        assertEquals(1, ((query[4].toInt() and 0xff) shl 8) or (query[5].toInt() and 0xff))
        assertEquals(listOf(0, 5, 0, 1), query.takeLast(4).map { it.toInt() and 0xff })
    }
    @Test
    fun parsesCnameAnswer() {
        val out = ByteArrayOutputStream()
        out.u16(0x4d54); out.u16(0x8180); out.u16(0); out.u16(1); out.u16(0); out.u16(0)
        out.name("androidenrollment.acme.example"); out.u16(5); out.u16(1)
        out.write(byteArrayOf(0, 0, 0, 60))
        val target = ByteArrayOutputStream().apply { name("acme.enroll.mattrax.app") }.toByteArray()
        out.u16(target.size); out.write(target)
        assertEquals(listOf("acme.enroll.mattrax.app"), DnsMessage.parseCnameTargets(out.toByteArray()))
    }
    private fun ByteArrayOutputStream.u16(value: Int) { write((value shr 8) and 0xff); write(value and 0xff) }
    private fun ByteArrayOutputStream.name(value: String) {
        for (label in value.split('.')) { val bytes = label.toByteArray(Charsets.US_ASCII); write(bytes.size); write(bytes) }
        write(0)
    }
}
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
class EnrollUriInspectorTest {
    @Test
    fun bareLinkOpensSetup() {
        val summary = EnrollUriInspector.inspect("mattrax://enroll")
        assertEquals(EnrollUriSummary.Kind.BARE, summary.kind)
        assertFalse(summary.requiresConfirmation)
    }
    @Test
    fun adminTokenLinkRequiresConfirmationAndHidesToken() {
        val token = "super-secret-one-time-token"
        val uri = "mattrax://enroll?v=1&server=https%3A%2F%2Fmdm.acme.example&ca=abc&token=" + token + "&mode=device_owner"
        val summary = EnrollUriInspector.inspect(uri)
        assertEquals(EnrollUriSummary.Kind.TOKEN, summary.kind)
        assertTrue(summary.requiresConfirmation)
        assertEquals("https://mdm.acme.example", summary.server)
        assertEquals("device_owner", summary.mode)
        assertFalse(summary.display.contains(token))
        assertFalse(summary.toString().contains(token))
    }
    @Test
    fun emailLinkRequiresConfirmation() {
        val summary = EnrollUriInspector.inspect("mattrax://enroll?v=1&email=alice%40example.com&mode=work_profile")
        assertEquals(EnrollUriSummary.Kind.EMAIL, summary.kind)
        assertTrue(summary.requiresConfirmation)
        assertEquals("alice@example.com", summary.email)
        assertEquals("work_profile", summary.mode)
    }
    @Test
    fun callbackIsRoutedAsCallback() {
        val summary = EnrollUriInspector.inspect("mattrax://enroll/callback?v=1&session=ens_1&state=abc&code=one-time-code")
        assertEquals(EnrollUriSummary.Kind.CALLBACK, summary.kind)
        assertTrue(EnrollUriInspector.isCallbackUri("mattrax://enroll/callback?v=1&code=x"))
        assertFalse(summary.toString().contains("one-time-code"))
    }
    @Test
    fun invalidAndUnknownLinksAreClassified() {
        assertEquals(EnrollUriSummary.Kind.INVALID, EnrollUriInspector.inspect("https://example.com").kind)
        assertEquals(EnrollUriSummary.Kind.INVALID, EnrollUriInspector.inspect("mattrax://enroll/other").kind)
        assertEquals(EnrollUriSummary.Kind.INVALID, EnrollUriInspector.inspect("mattrax://enroll?v=2&email=alice%40example.com").kind)
    }
}
class ProvisioningExtrasTest {
    @Test
    fun extractsOnlyAllowListedNonBlankValues() {
        val extras = ProvisioningExtras.extract(mapOf("server" to "https://mdm.example", "token" to "tok", "ca" to "pin", "mode" to "device_owner", "ignored" to "value", "email" to ""))
        assertEquals(listOf("server", "token", "ca", "mode"), extras.keys.toList())
        assertEquals("https://mdm.example", extras["server"])
        assertTrue("ignored" !in extras)
    }
}
class UserErrorsTest {
    @Test
    fun discoveryFailureCombinesGuidanceAndAdminDetail() {
        val copy = UserErrors.describe("discovery_not_found", "No DNS record was found for androidenrollment.example.com.")
        assertNotNull(copy)
        assertEquals("We couldn't find your organisation", copy!!.title)
        assertTrue(copy.message.contains("work email address is correct"))
        assertTrue(copy.message.contains("Ask your IT administrator"))
        assertTrue(copy.message.contains("discovery_not_found"))
        assertTrue(copy.message.contains("androidenrollment.example.com"))
        assertFalse(copy.title.contains("_"))
    }
    @Test
    fun httpErrorsExplainTheNextStep() {
        val notFound = UserErrors.describe("http_404")
        assertEquals("We couldn't reach your organisation's Mattrax server", notFound!!.title)
        assertTrue(notFound.message.contains("http_404"))
        val serverError = UserErrors.describe("http_503")
        assertEquals("Your organisation's Mattrax server had a problem", serverError!!.title)
    }
    @Test
    fun simpleFixesStayShort() {
        val copy = UserErrors.describe("invalid_email", "invalid email address")
        assertEquals("Check your work email", copy!!.title)
        assertFalse(copy.message.contains("IT administrator"))
        assertFalse(copy.message.contains("invalid_email"))
    }
    @Test
    fun unknownErrorsKeepTheCodeForDebugging() {
        val copy = UserErrors.describe("brand_new_error", "something technical")
        assertEquals("Something went wrong", copy!!.title)
        assertTrue(copy.message.contains("brand_new_error"))
        assertTrue(copy.message.contains("something technical"))
    }
}
