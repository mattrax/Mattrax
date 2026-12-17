package app.mattrax.mdm

import org.json.JSONArray
import org.json.JSONObject

data class DeclarationUi(
    val id: String,
    val token: String,
    val state: String,
    val error: String?,
)

data class CertificateUi(
    val alias: String?,
    val backing: String?,
    val expiresAt: String?,
)

data class DiscoveryUi(
    val tenantName: String?,
    val tenantId: String?,
    val serverUrl: String?,
    val domain: String?,
    val supportedModes: List<String>,
    val selectedMode: String?,
    val email: String?,
)

data class EnrollmentUi(
    val authorizationUrl: String?,
    val status: String?,
    val error: String?,
    val mode: String?,
    val email: String?,
)

data class Snapshot(
    val enrolled: Boolean,
    val serverUrl: String?,
    val tenantName: String?,
    val tenantId: String?,
    val deviceId: String?,
    val mode: String?,
    val lastSyncAt: String?,
    val lastError: String?,
    val syncInProgress: Boolean,
    val userUnenrollAllowed: Boolean,
    val desired: List<DeclarationUi>,
    val declarations: List<DeclarationUi>,
    val certificate: CertificateUi?,
    val discovery: DiscoveryUi?,
    val enrollmentInProgress: EnrollmentUi?,
) {
    companion object {
        fun empty(error: String?): Snapshot = Snapshot(
            enrolled = false,
            serverUrl = null,
            tenantName = null,
            tenantId = null,
            deviceId = null,
            mode = null,
            lastSyncAt = null,
            lastError = error,
            syncInProgress = false,
            userUnenrollAllowed = false,
            desired = emptyList(),
            declarations = emptyList(),
            certificate = null,
            discovery = null,
            enrollmentInProgress = null,
        )
    }
}

/** Parses the Rust snapshot JSON into view data without keeping any state of its own. */
object SnapshotParser {
    fun parse(json: String): Snapshot {
        val root = try {
            JSONObject(json)
        } catch (_: Exception) {
            return Snapshot.empty("invalid_snapshot")
        }
        val enrollmentObject = root.optJSONObject("enrollment_in_progress")
            ?: root.optJSONObject("enrollmentInProgress")
        return Snapshot(
            enrolled = root.optBoolean("enrolled", false),
            serverUrl = stringOrNull(root, "server_url", "serverUrl"),
            tenantName = stringOrNull(root, "tenant_name", "tenantName"),
            tenantId = stringOrNull(root, "tenant_id", "tenantId"),
            deviceId = stringOrNull(root, "device_id", "deviceId"),
            mode = stringOrNull(root, "mode"),
            lastSyncAt = stringOrNull(root, "last_sync_at", "lastSyncAt"),
            lastError = stringOrNull(root, "last_error", "lastError"),
            syncInProgress = root.optBoolean("sync_in_progress", root.optBoolean("syncInProgress", false)),
            userUnenrollAllowed = root.optBoolean("user_unenroll_allowed", false),
            desired = parseDeclarations(root.optJSONArray("desired")),
            declarations = parseDeclarations(root.optJSONArray("declarations")),
            certificate = root.optJSONObject("certificate")?.let {
                CertificateUi(
                    alias = stringOrNull(it, "alias"),
                    backing = stringOrNull(it, "backing"),
                    expiresAt = stringOrNull(it, "expires_at", "expiresAt"),
                )
            },
            discovery = root.optJSONObject("discovery")?.let { parseDiscovery(it) },
            enrollmentInProgress = enrollmentObject?.let { parseEnrollment(it) },
        )
    }

    private fun parseDeclarations(array: JSONArray?): List<DeclarationUi> {
        if (array == null) return emptyList()
        val result = ArrayList<DeclarationUi>(array.length())
        for (index in 0 until array.length()) {
            val item = array.optJSONObject(index) ?: continue
            val id = stringOrNull(item, "id") ?: continue
            result.add(
                DeclarationUi(
                    id = id,
                    token = stringOrNull(item, "token") ?: "",
                    state = stringOrNull(item, "state") ?: "unknown",
                    error = stringOrNull(item, "error"),
                ),
            )
        }
        return result
    }

    private fun parseDiscovery(obj: JSONObject): DiscoveryUi {
        val tenant = obj.optJSONObject("tenant")
        val modesArray = obj.optJSONArray("supported_modes")
            ?: obj.optJSONArray("supportedModes")
            ?: obj.optJSONArray("modes")
        val modes = ArrayList<String>()
        if (modesArray != null) {
            for (index in 0 until modesArray.length()) {
                val value = modesArray.optString(index, "")
                if (value.isNotBlank()) modes.add(value)
            }
        }
        return DiscoveryUi(
            tenantName = stringOrNull(obj, "tenant_name", "tenantName", "name")
                ?: tenant?.let { stringOrNull(it, "name") },
            tenantId = stringOrNull(obj, "tenant_id", "tenantId")
                ?: tenant?.let { stringOrNull(it, "id") },
            serverUrl = stringOrNull(obj, "server_url", "serverUrl", "server"),
            domain = stringOrNull(obj, "domain"),
            supportedModes = modes,
            selectedMode = stringOrNull(obj, "mode"),
            email = stringOrNull(obj, "email"),
        )
    }

    private fun parseEnrollment(obj: JSONObject): EnrollmentUi = EnrollmentUi(
        authorizationUrl = stringOrNull(
            obj,
            "authorization_url",
            "authorizationUrl",
            "auth_url",
            "authUrl",
            "url",
        ),
        status = stringOrNull(obj, "status", "stage", "state", "message"),
        error = stringOrNull(obj, "error"),
        mode = stringOrNull(obj, "mode"),
        email = stringOrNull(obj, "email"),
    )

    private fun stringOrNull(obj: JSONObject, vararg keys: String): String? {
        for (key in keys) {
            if (!obj.has(key) || obj.isNull(key)) continue
            val value = obj.opt(key)
            if (value is String && value.isNotBlank()) return value
        }
        return null
    }
}
