package app.mattrax.mdm

import org.json.JSONObject

/** Builds the exact intent JSON shapes documented in docs/android-dm-bridge.md. */
object EnrollmentIntents {
    private fun intent(kind: String, configure: JSONObject.() -> Unit = {}): String =
        JSONObject().put("kind", kind).apply(configure).toString()

    fun syncNow(): String = intent("sync_now")

    fun unenroll(): String = intent("unenroll")

    fun screenOpened(): String = intent("screen_opened")

    private fun uriIntent(kind: String, uri: String): String = intent(kind) { put("uri", uri) }

    fun enrollUri(uri: String): String = uriIntent("enroll_uri", uri)

    fun enrollCallback(uri: String): String = uriIntent("enroll_callback", uri)

    fun enrollEmail(email: String, mode: String): String = intent("enroll_email") {
        put("email", email)
        put("mode", mode)
    }

    fun enrollProvisioning(extras: Map<String, String>): String {
        val safe = ProvisioningExtras.extract(extras)
        return intent("enroll_provisioning") {
            put("extras", JSONObject().apply {
                for (key in ProvisioningExtras.KEYS) safe[key]?.let { put(key, it) }
            })
        }
    }
}
