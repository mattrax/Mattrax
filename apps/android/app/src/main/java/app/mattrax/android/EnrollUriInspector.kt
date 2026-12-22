package app.mattrax.android
import app.mattrax.android.EnrollUriSummary.Kind
import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.nio.charset.CodingErrorAction
import java.nio.charset.StandardCharsets
/**
 * Pure, non-authoritative classification of mattrax:// URIs for UI decisions
 * (showing a confirmation dialog, routing callbacks). The Rust parser remains
 * the sole validator and treats every parameter as untrusted.
 */
data class EnrollUriSummary(
    val kind: Kind,
    val server: String? = null,
    val mode: String? = null,
    val email: String? = null,
    val reason: String? = null,
) {
    enum class Kind { BARE, EMAIL, TOKEN, CALLBACK, INVALID }
    val requiresConfirmation: Boolean get() = kind == Kind.EMAIL || kind == Kind.TOKEN
    val display: String get() = when (kind) {
        Kind.BARE -> "Open Mattrax enrollment setup"
        Kind.CALLBACK -> "Enrollment callback"
        Kind.TOKEN -> "Administrator enrollment link" + describe()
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
    }
}
object EnrollUriInspector {
    private val RECOGNISED = setOf("v", "email", "token", "server", "key", "mode", "session", "state", "code", "error")
    fun isCallbackUri(raw: String): Boolean = inspect(raw).kind == Kind.CALLBACK
    fun inspect(raw: String): EnrollUriSummary {
        val schemeEnd = raw.indexOf("://")
        if (schemeEnd <= 0 || !raw.substring(0, schemeEnd).equals("mattrax", ignoreCase = true)) {
            return invalid("Unsupported URI scheme")
        }
        val rest = raw.substring(schemeEnd + 3).substringBefore('#')
        val authorityPath = rest.substringBefore('?')
        val query = rest.substringAfter('?', "")
        val host = authorityPath.substringBefore('/')
        val path = authorityPath.substringAfter('/', "")
        if (!host.equals("enroll", ignoreCase = true)) return invalid("Unsupported enrollment host")
        val params = parseParams(query)
        val pathName = path.trim('/')
        if (pathName == "callback") return EnrollUriSummary(Kind.CALLBACK)
        if (pathName.isNotEmpty()) return invalid("Unknown enrollment path")
        if (params.isEmpty()) return EnrollUriSummary(Kind.BARE)
        val version = params["v"]
        if (version != "2") {
            return EnrollUriSummary(Kind.INVALID, reason = "Unsupported enrollment link version; update the app")
        }
        val mode = params["mode"]?.takeIf { it == "work_profile" || it == "device_owner" }
        val email = params["email"]?.takeIf { it.isNotBlank() }
        if (params.containsKey("token")) {
            return EnrollUriSummary(
                Kind.TOKEN, server = params["server"]?.takeIf { it.startsWith("https://") }, mode = mode,
            )
        }
        if (email != null) return EnrollUriSummary(Kind.EMAIL, email = email, mode = mode)
        return invalid("Missing enrollment parameters")
    }
    private fun invalid(reason: String): EnrollUriSummary = EnrollUriSummary(Kind.INVALID, reason = reason)
    private fun parseParams(query: String): Map<String, String> {
        val result = LinkedHashMap<String, String>()
        for (pair in query.split('&')) {
            if (pair.isEmpty()) continue
            val equals = pair.indexOf('=')
            val key = percentDecode(if (equals >= 0) pair.substring(0, equals) else pair) ?: continue
            if (key !in RECOGNISED || result.containsKey(key)) continue
            val value = percentDecode(if (equals >= 0) pair.substring(equals + 1) else "") ?: continue
            result[key] = value
        }
        return result
    }
    private fun percentDecode(input: String): String? {
        val bytes = ByteArrayOutputStream()
        var index = 0
        while (index < input.length) {
            val char = input[index]
            when {
                char == '%' -> {
                    if (index + 2 >= input.length) return null
                    val high = input[index + 1].digitToIntOrNull(16) ?: return null
                    val low = input[index + 2].digitToIntOrNull(16) ?: return null
                    bytes.write((high shl 4) or low)
                    index += 3
                }
                char == '+' -> { bytes.write(' '.code); index++ }
                else -> {
                    val encoded = char.toString().toByteArray(StandardCharsets.UTF_8)
                    bytes.write(encoded, 0, encoded.size)
                    index++
                }
            }
        }
        return try {
            StandardCharsets.UTF_8.newDecoder()
                .onMalformedInput(CodingErrorAction.REPORT)
                .onUnmappableCharacter(CodingErrorAction.REPORT)
                .decode(ByteBuffer.wrap(bytes.toByteArray())).toString()
        } catch (_: Exception) { null }
    }
}
