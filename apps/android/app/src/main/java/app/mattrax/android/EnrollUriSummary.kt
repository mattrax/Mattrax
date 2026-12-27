package app.mattrax.android

import org.json.JSONObject

/**
 * How an enrollment link is presented. The Rust parser classifies the link
 * (`nativeInspectEnrollUri`); this only chooses the copy shown for it.
 */
data class EnrollUriSummary(
    val kind: Kind,
    val server: String? = null,
    val mode: String? = null,
    val email: String? = null,
    val reason: String? = null,
) {
    enum class Kind { BARE, EMAIL, URL, CALLBACK, INVALID }

    val requiresConfirmation: Boolean get() = kind == Kind.EMAIL || kind == Kind.URL

    val display: String get() = when (kind) {
        Kind.BARE -> "Open Mattrax enrollment setup"
        Kind.CALLBACK -> "Enrollment callback"
        Kind.URL -> "Organisation enrollment link" + describe()
        Kind.EMAIL -> "Enrollment link" + describe()
        Kind.INVALID -> "Invalid enrollment link"
    }

    private fun describe(): String = listOfNotNull(
        server?.let { " for $it" }, email?.let { " for $it" }, mode?.let { " (" + modeLabel(it) + ")" },
    ).joinToString("")

    companion object {
        fun modeLabel(mode: String): String = when (mode) {
            "work_profile" -> "work profile"
            "device_owner" -> "device owner"
            else -> mode
        }

        fun fromJson(raw: String): EnrollUriSummary {
            val json = JSONObject(raw)
            return EnrollUriSummary(
                kind = Kind.valueOf(json.getString("kind").uppercase()),
                server = json.nullableString("server"),
                mode = json.nullableString("mode"),
                email = json.nullableString("email"),
                reason = json.nullableString("reason"),
            )
        }

        private fun JSONObject.nullableString(key: String): String? = if (isNull(key)) null else getString(key)
    }
}
