package app.mattrax.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ProvisioningExtrasTest {
    @Test
    fun extractsOnlyAllowListedNonBlankValues() {
        val extras = ProvisioningExtras.extract(
            mapOf(
                "url" to "https://mdm.example/enroll/mtenr_1",
                "server" to "https://mdm.example",
                "token" to "tok",
                "key" to "pin",
                "mode" to "device_owner",
                "ignored" to "value",
                "email" to "",
            ),
        )
        assertEquals(listOf("url", "server", "token", "key", "mode"), extras.keys.toList())
        assertEquals("https://mdm.example", extras["server"])
        assertTrue("ignored" !in extras)
    }

}
