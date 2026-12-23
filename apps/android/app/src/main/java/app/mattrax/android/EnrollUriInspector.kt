package app.mattrax.android
import app.mattrax.android.EnrollUriSummary.Kind
import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.nio.charset.CodingErrorAction
import java.nio.charset.StandardCharsets
import java.util.Base64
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
    enum class Kind { BARE, EMAIL, TOKEN, URL, CALLBACK, INVALID }
    val requiresConfirmation: Boolean get() = kind == Kind.EMAIL || kind == Kind.TOKEN || kind == Kind.URL
    val display: String get() = when (kind) {
        Kind.BARE -> "Open Mattrax enrollment setup"
        Kind.CALLBACK -> "Enrollment callback"
        Kind.TOKEN -> "Administrator enrollment link" + describe()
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
    }
}
object EnrollUriInspector {
    private val RECOGNISED = setOf("v", "email", "token", "server", "key", "mode", "id", "url")
    private val MODES = setOf("work_profile", "device_owner")
    private const val MAX_PARAM_LEN = 4096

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
        val params = parseParams(query) ?: return invalid("Malformed enrollment link")
        val pathName = path.trim('/')
        if (pathName == "callback") return EnrollUriSummary(Kind.CALLBACK)
        if (pathName.isNotEmpty()) return invalid("Unknown enrollment path")
        if (params.isEmpty()) return EnrollUriSummary(Kind.BARE)
        if (params["v"] != "2") return invalid("Unsupported enrollment link version; update the app")
        val mode = params["mode"]
        if (mode != null && mode !in MODES) return invalid("Unknown management mode")
        val email = params["email"]
        val token = params["token"]
        val url = params["url"]
        if (url != null) {
            if (email != null || token != null || params.containsKey("server")) {
                return invalid("The enrollment URL can't be combined with an email, token or server")
            }
            val server = enrollmentUrlServer(url) ?: return invalid("Invalid enrollment URL")
            val key = params["key"]
            if (key != null && !isKeyPin(key)) return invalid("Invalid server key pin")
            return EnrollUriSummary(Kind.URL, server = server, mode = mode)
        }
        if (email != null && token != null) return invalid("Email and token are mutually exclusive")
        if (token != null) {
            val server = params["server"]
            val key = params["key"]
            if (mode == null || server == null || key == null) {
                return invalid("Missing enrollment parameters")
            }
            if (!isHttpsOrigin(server)) return invalid("Server must be an https origin")
            if (!isKeyPin(key)) return invalid("Invalid server key pin")
            if (!isToken(token)) return invalid("Invalid enrollment token")
            return EnrollUriSummary(Kind.TOKEN, server = server, mode = mode)
        }
        if (email == null) return invalid("Missing enrollment parameters")
        if (params.containsKey("server") || params.containsKey("key")) {
            return invalid("Server and key are only valid with a token")
        }
        if (!email.contains('@') || email.any { it.isWhitespace() }) return invalid("Invalid email address")
        return EnrollUriSummary(Kind.EMAIL, email = email, mode = mode)
    }

    private fun invalid(reason: String): EnrollUriSummary = EnrollUriSummary(Kind.INVALID, reason = reason)

    private fun isHttpsOrigin(server: String): Boolean {
        val rest = server.removePrefix("https://")
        if (rest == server || rest.isEmpty()) return false
        return rest.none { it == '/' || it == '?' || it == '#' || it == '@' || it.isWhitespace() }
    }

    private fun enrollmentUrlServer(url: String): String? {
        val rest = url.removePrefix("https://")
        if (rest == url) return null
        val host = rest.substringBefore('/')
        val server = "https://$host"
        if (!isHttpsOrigin(server)) return null
        val token = rest.substringAfter('/', "").removePrefix("enroll/")
        if (token == rest.substringAfter('/', "") || token.any { it in "/?#%" } || !isToken(token)) return null
        return server
    }

    private fun isToken(token: String): Boolean =
        token.isNotEmpty() && token.toByteArray(StandardCharsets.UTF_8).size <= 512 &&
            token.none { it.isISOControl() || it.isWhitespace() }

    private fun isKeyPin(key: String): Boolean {
        if (key.contains('=')) return false
        return try {
            Base64.getUrlDecoder().decode(key).size == 32
        } catch (_: IllegalArgumentException) {
            false
        }
    }

    private fun parseParams(query: String): Map<String, String>? {
        val result = LinkedHashMap<String, String>()
        for (pair in query.split('&')) {
            if (pair.isEmpty()) continue
            val equals = pair.indexOf('=')
            val key = percentDecode(if (equals >= 0) pair.substring(0, equals) else pair) ?: return null
            val value = percentDecode(if (equals >= 0) pair.substring(equals + 1) else "") ?: return null
            if (value.toByteArray(StandardCharsets.UTF_8).size > MAX_PARAM_LEN) return null
            if (key !in RECOGNISED) continue
            if (result.put(key, value) != null) return null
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
