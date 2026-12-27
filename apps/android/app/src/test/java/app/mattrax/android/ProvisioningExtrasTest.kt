package app.mattrax.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ProvisioningExtrasTest {
    @Test
    fun extractsOnlyAllowListedNonBlankValues() {
        val extras = ProvisioningExtras.extract(
            mapOf(
                "url" to "https://mdm.example/enroll/tnt_01JABCDEFGHJKMNPQRSTVWXYZ0",
                "key" to "pin",
                "mode" to "device_owner",
                "server" to "https://mdm.example",
                "token" to "tnt_01JABCDEFGHJKMNPQRSTVWXYZ0",
                "ignored" to "value",
                "email" to "",
            ),
        )
        assertEquals(listOf("url", "key", "mode"), extras.keys.toList())
        assertTrue("server" !in extras)
        assertTrue("token" !in extras)
    }

}
