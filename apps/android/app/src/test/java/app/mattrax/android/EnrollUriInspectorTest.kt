package app.mattrax.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class EnrollUriInspectorTest {
    @Test
    fun bareLinkOpensSetup() {
        val summary = EnrollUriInspector.inspect("mattrax://enroll")
        assertEquals(EnrollUriSummary.Kind.BARE, summary.kind)
        assertFalse(summary.requiresConfirmation)
    }

    private val pin = "A".repeat(43)
    private val TENANT = "tnt_01JABCDEFGHJKMNPQRSTVWXYZ0"

    @Test
    fun adminTokenLinkRequiresConfirmationAndHidesToken() {
        val token = TENANT
        val uri = "mattrax://enroll?v=2&server=https%3A%2F%2Fmdm.acme.example&key=$pin&token=" +
            token + "&mode=device_owner"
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
        val summary = EnrollUriInspector.inspect("mattrax://enroll?v=2&email=alice%40example.com&mode=work_profile")
        assertEquals(EnrollUriSummary.Kind.EMAIL, summary.kind)
        assertTrue(summary.requiresConfirmation)
        assertEquals("alice@example.com", summary.email)
        assertEquals("work_profile", summary.mode)
    }

    @Test
    fun emailLinkWithoutModeLetsDiscoveryChoose() {
        val summary = EnrollUriInspector.inspect("mattrax://enroll?v=2&email=alice%40example.com")
        assertEquals(EnrollUriSummary.Kind.EMAIL, summary.kind)
        assertEquals(null, summary.mode)
    }

    @Test
    fun unrecognisedParametersAreIgnoredLikeTheRustParser() {
        val summary = EnrollUriInspector.inspect("mattrax://enroll?future=1")
        assertEquals(EnrollUriSummary.Kind.BARE, summary.kind)
    }

    @Test
    fun enrollmentUrlLinkRequiresConfirmationAndNamesTheServer() {
        val uri = "mattrax://enroll?v=2&url=https%3A%2F%2Fmdm.acme.example%2Fenroll%2F$TENANT&key=$pin"
        val summary = EnrollUriInspector.inspect(uri)
        assertEquals(EnrollUriSummary.Kind.URL, summary.kind)
        assertEquals("https://mdm.acme.example", summary.server)
        assertEquals(null, summary.mode)
        assertTrue(summary.requiresConfirmation)
        assertFalse(summary.display.contains(TENANT))
        val withMode = EnrollUriInspector.inspect(
            "mattrax://enroll?v=2&url=https%3A%2F%2Fmdm.example%3A8443%2Fenroll%2F$TENANT&mode=work_profile",
        )
        assertEquals(EnrollUriSummary.Kind.URL, withMode.kind)
        assertEquals("https://mdm.example:8443", withMode.server)
        assertEquals("work_profile", withMode.mode)
    }

    @Test
    fun callbackIsRoutedAsCallback() {
        val summary = EnrollUriInspector.inspect(
            "mattrax://enroll/callback?id=ens_1",
        )
        assertEquals(EnrollUriSummary.Kind.CALLBACK, summary.kind)
        assertTrue(EnrollUriInspector.isCallbackUri("mattrax://enroll/callback?id=ens_1"))
        assertFalse(summary.toString().contains("one-time-code"))
    }

    @Test
    fun invalidAndUnknownLinksAreClassified() {
        assertEquals(EnrollUriSummary.Kind.INVALID, EnrollUriInspector.inspect("https://example.com").kind)
        assertEquals(EnrollUriSummary.Kind.INVALID, EnrollUriInspector.inspect("mattrax://enroll/other").kind)
        listOf(
            "mattrax://enroll?email=alice%40example.com",
            "mattrax://enroll?v=1&email=alice%40example.com",
            "mattrax://enroll?v=2",
            "mattrax://enroll?v=2&email=alice%40example.com&email=bob%40example.com",
            "mattrax://enroll?v=2&email=alice%40example.com&token=t&mode=device_owner",
            "mattrax://enroll?v=2&email=alice%40example.com&mode=kiosk",
            "mattrax://enroll?v=2&email=alice%40example.com&server=https%3A%2F%2Fmdm.example",
            "mattrax://enroll?v=2&email=alice%40example.com%ZZ",
            "mattrax://enroll?v=2&token=t&mode=device_owner",
            "mattrax://enroll?v=2&token=t&mode=device_owner&server=http%3A%2F%2Fmdm.example&key=$pin",
            "mattrax://enroll?v=2&token=t&mode=device_owner&server=https%3A%2F%2Fmdm.example%2Fpath&key=$pin",
            "mattrax://enroll?v=2&token=t&mode=device_owner&server=https%3A%2F%2Fmdm.example&key=abc",
            "mattrax://enroll?v=2&token=&mode=device_owner&server=https%3A%2F%2Fmdm.example&key=$pin",
            "mattrax://enroll?url=https%3A%2F%2Fmdm.example%2Fenroll%2Ft",
            "mattrax://enroll?v=2&url=http%3A%2F%2Fmdm.example%2Fenroll%2Ft",
            "mattrax://enroll?v=2&url=https%3A%2F%2Fmdm.example%2Fenroll%2F",
            "mattrax://enroll?v=2&url=https%3A%2F%2Fmdm.example%2Fother%2Ft",
            "mattrax://enroll?v=2&url=https%3A%2F%2Fmdm.example%2Fenroll%2Ft%2Fx",
            "mattrax://enroll?v=2&url=https%3A%2F%2Fu%40mdm.example%2Fenroll%2Ft",
            "mattrax://enroll?v=2&url=https%3A%2F%2Fmdm.example%2Fenroll%2Ft&key=abc",
            "mattrax://enroll?v=2&url=https%3A%2F%2Fmdm.example%2Fenroll%2Ft&token=t",
            "mattrax://enroll?v=2&url=https%3A%2F%2Fmdm.example%2Fenroll%2Ft&email=a%40b.com",
            "mattrax://enroll?v=2&url=https%3A%2F%2Fmdm.example%2Fenroll%2Ft&server=https%3A%2F%2Fmdm.example",
            "mattrax://enroll?v=2&url=https%3A%2F%2Fmdm.example%2Fenroll%2Fmtenr_abc",
            "mattrax://enroll?v=2&server=https%3A%2F%2Fmdm.example&key=$pin&token=mtenr_abc&mode=device_owner",
        ).forEach { uri ->
            assertEquals(uri, EnrollUriSummary.Kind.INVALID, EnrollUriInspector.inspect(uri).kind)
        }
    }
}
