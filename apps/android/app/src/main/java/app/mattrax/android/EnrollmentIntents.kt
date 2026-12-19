package app.mattrax.android

import org.json.JSONObject

/** Builds the exact intent JSON shapes documented in docs/android-dm-bridge.md. */
object EnrollmentIntents {
    private fun intent(kind: String, configure: JSONObject.() -> Unit = {}): String =
        JSONObject().put("kind", kind).apply(configure).toString()

    fun syncNow(): String = intent("sync_now")
    fun unenroll(): String = intent("unenroll")
    fun screenOpened(): String = intent("screen_opened")
    fun enrollUri(uri: String): String = intent("enroll_uri") { put("uri", uri) }
    fun enrollCallback(uri: String): String = intent("enroll_callback") { put("uri", uri) }
    fun enrollEmail(email: String, mode: String): String =
        intent("enroll_email") { put("email", email); put("mode", mode) }

    fun enrollProvisioning(extras: Map<String, String>): String {
        val safe = ProvisioningExtras.extract(extras)
        return intent("enroll_provisioning") {
            put("extras", JSONObject().apply {
                for (key in ProvisioningExtras.KEYS) safe[key]?.let { put(key, it) }
            })
        }
    }
}
