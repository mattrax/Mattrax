package app.mattrax.mdm

import org.json.JSONObject

/** Builds the exact intent JSON shapes documented in docs/android-dm-bridge.md. */
object EnrollmentIntents {
    fun syncNow(): String = JSONObject().put("kind", "sync_now").toString()

    fun unenroll(): String = JSONObject().put("kind", "unenroll").toString()

    fun screenOpened(): String = JSONObject().put("kind", "screen_opened").toString()

    fun enrollUri(uri: String): String =
        JSONObject()
            .put("kind", "enroll_uri")
            .put("uri", uri)
            .toString()

    fun enrollCallback(uri: String): String =
        JSONObject()
            .put("kind", "enroll_callback")
            .put("uri", uri)
            .toString()

    fun enrollEmail(email: String, mode: String): String =
        JSONObject()
            .put("kind", "enroll_email")
            .put("email", email)
            .put("mode", mode)
            .toString()

    fun enrollProvisioning(extras: Map<String, String>): String {
        val safe = ProvisioningExtras.extract(extras.mapValues { it.value as String? })
        val extrasJson = JSONObject()
        for (key in ProvisioningExtras.KEYS) {
            val value = safe[key] ?: continue
            extrasJson.put(key, value)
        }
        return JSONObject()
            .put("kind", "enroll_provisioning")
            .put("extras", extrasJson)
            .toString()
    }
}
