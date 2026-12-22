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

    @Test
    fun adminTokenLinkRequiresConfirmationAndHidesToken() {
        val token = "super-secret-one-time-token"
        val uri = "mattrax://enroll?v=2&server=https%3A%2F%2Fmdm.acme.example&key=abc&token=" +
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
    fun callbackIsRoutedAsCallback() {
        val summary = EnrollUriInspector.inspect(
            "mattrax://enroll/callback?v=2&session=ens_1&state=abc&code=one-time-code",
        )
        assertEquals(EnrollUriSummary.Kind.CALLBACK, summary.kind)
        assertTrue(EnrollUriInspector.isCallbackUri("mattrax://enroll/callback?v=2&code=x"))
        assertFalse(summary.toString().contains("one-time-code"))
    }

    @Test
    fun invalidAndUnknownLinksAreClassified() {
        assertEquals(EnrollUriSummary.Kind.INVALID, EnrollUriInspector.inspect("https://example.com").kind)
        assertEquals(EnrollUriSummary.Kind.INVALID, EnrollUriInspector.inspect("mattrax://enroll/other").kind)
        assertEquals(
            EnrollUriSummary.Kind.INVALID,
            EnrollUriInspector.inspect("mattrax://enroll?v=2&email=alice%40example.com").kind,
        )
    }
}
