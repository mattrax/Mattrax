package app.mattrax.mdm

import java.io.ByteArrayOutputStream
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
    val version: String? = null,
    val reason: String? = null,
) {
    enum class Kind { BARE, EMAIL, TOKEN, CALLBACK, INVALID }

    val requiresConfirmation: Boolean
        get() = kind == Kind.EMAIL || kind == Kind.TOKEN

    val display: String
        get() = when (kind) {
            Kind.BARE -> "Open Mattrax enrollment setup"
            Kind.CALLBACK -> "Enrollment callback"
            Kind.TOKEN -> buildString {
                append("Administrator enrollment link")
                server?.let { append(" for ").append(it) }
                mode?.let { append(" (").append(modeLabel(it)).append(")") }
            }
            Kind.EMAIL -> buildString {
                append("Enrollment link")
                email?.let { append(" for ").append(it) }
                mode?.let { append(" (").append(modeLabel(it)).append(")") }
            }
            Kind.INVALID -> "Invalid enrollment link"
        }

    companion object {
        fun modeLabel(mode: String): String = when (mode) {
            "work_profile" -> "work profile"
            "device_owner" -> "device owner"
            else -> mode
        }
    }
}

object EnrollUriInspector {
    fun isCallbackUri(raw: String): Boolean = inspect(raw).kind == EnrollUriSummary.Kind.CALLBACK

    fun inspect(raw: String): EnrollUriSummary {
        val schemeEnd = raw.indexOf("://")
        if (schemeEnd <= 0 || !raw.substring(0, schemeEnd).equals("mattrax", ignoreCase = true)) {
            return EnrollUriSummary(EnrollUriSummary.Kind.INVALID, reason = "Unsupported URI scheme")
        }
        var rest = raw.substring(schemeEnd + 3)
        val fragment = rest.indexOf('#')
        if (fragment >= 0) rest = rest.substring(0, fragment)
        val queryIndex = rest.indexOf('?')
        val authorityPath = if (queryIndex >= 0) rest.substring(0, queryIndex) else rest
        val query = if (queryIndex >= 0) rest.substring(queryIndex + 1) else ""
        val slash = authorityPath.indexOf('/')
        val host = if (slash >= 0) authorityPath.substring(0, slash) else authorityPath
        val path = if (slash >= 0) authorityPath.substring(slash + 1) else ""
        if (!host.equals("enroll", ignoreCase = true)) {
            return EnrollUriSummary(EnrollUriSummary.Kind.INVALID, reason = "Unsupported enrollment host")
        }
        val params = parseParams(query)
        if (path.trim('/') == "callback") {
            return EnrollUriSummary(EnrollUriSummary.Kind.CALLBACK)
        }
        if (path.trim('/').isNotEmpty()) {
            return EnrollUriSummary(EnrollUriSummary.Kind.INVALID, reason = "Unknown enrollment path")
        }
        if (params.isEmpty()) {
            return EnrollUriSummary(EnrollUriSummary.Kind.BARE)
        }
        val version = params["v"]
        if (version != "1") {
            return EnrollUriSummary(
                kind = EnrollUriSummary.Kind.INVALID,
                version = version,
                reason = "Unsupported enrollment link version; update the app",
            )
        }
        val mode = params["mode"]?.takeIf { it == "work_profile" || it == "device_owner" }
        val tokenPresent = params.containsKey("token")
        val email = params["email"]?.takeIf { it.isNotBlank() }
        val server = params["server"]?.takeIf { it.startsWith("https://") }
        if (tokenPresent) {
            return EnrollUriSummary(
                kind = EnrollUriSummary.Kind.TOKEN,
                server = server,
                mode = mode,
                version = version,
                reason = if (version != "1") "Unsupported enrollment link version" else null,
            )
        }
        if (email != null) {
            return EnrollUriSummary(
                kind = EnrollUriSummary.Kind.EMAIL,
                email = email,
                mode = mode,
                version = version,
                reason = if (version != "1") "Unsupported enrollment link version" else null,
            )
        }
        return EnrollUriSummary(EnrollUriSummary.Kind.INVALID, reason = "Missing enrollment parameters")
    }

    private fun parseParams(query: String): Map<String, String> {
        if (query.isEmpty()) return emptyMap()
        val result = LinkedHashMap<String, String>()
        val recognised = setOf("v", "email", "token", "server", "ca", "mode", "session", "state", "code", "error")
        for (pair in query.split('&')) {
            if (pair.isEmpty()) continue
            val equals = pair.indexOf('=')
            val rawKey = if (equals >= 0) pair.substring(0, equals) else pair
            val rawValue = if (equals >= 0) pair.substring(equals + 1) else ""
            val key = percentDecode(rawKey) ?: continue
            if (key !in recognised) continue
            val value = percentDecode(rawValue) ?: continue
            if (!result.containsKey(key)) result[key] = value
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
                char == '+' -> {
                    bytes.write(' '.code)
                    index++
                }
                else -> {
                    val encoded = char.toString().toByteArray(StandardCharsets.UTF_8)
                    bytes.write(encoded, 0, encoded.size)
                    index++
                }
            }
        }
        return try {
            val decoder = StandardCharsets.UTF_8.newDecoder()
                .onMalformedInput(java.nio.charset.CodingErrorAction.REPORT)
                .onUnmappableCharacter(java.nio.charset.CodingErrorAction.REPORT)
            decoder.decode(java.nio.ByteBuffer.wrap(bytes.toByteArray())).toString()
        } catch (_: Exception) {
            null
        }
    }
}
