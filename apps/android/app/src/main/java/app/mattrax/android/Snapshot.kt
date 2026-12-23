package app.mattrax.android

import org.json.JSONArray
import org.json.JSONObject

data class DeclarationUi(val id: String, val token: String, val state: String, val error: String?)
data class DeviceKeyUi(val alias: String?, val backing: String?)
data class DiscoveryUi(
    val tenantName: String?, val tenantId: String?, val serverUrl: String?, val domain: String?,
    val supportedModes: List<String>,
)

/** The enrollment in progress: the code the approver types, and where to approve. */
data class EnrollmentUi(
    val flow: String?, val step: String?, val mode: String?, val userCode: String?,
    val authorizationUrl: String?, val discovery: DiscoveryUi?,
)

/** What an enrolled or unenrolling device shows. */
data class ManagedUi(
    val serverUrl: String?, val tenantName: String?, val tenantId: String?, val deviceId: String?,
    val mode: String?, val lastSyncAt: String?, val syncInProgress: Boolean, val userUnenrollAllowed: Boolean,
    val desired: List<DeclarationUi>, val declarations: List<DeclarationUi>, val deviceKey: DeviceKeyUi?,
)

/** Mirrors the engine's agent state. MdmApp renders it with an exhaustive when. */
sealed interface Snapshot {
    val lastError: String?
    val lastErrorDetail: String?

    data class Unenrolled(
        override val lastError: String? = null, override val lastErrorDetail: String? = null,
    ) : Snapshot

    data class Enrolling(
        override val lastError: String?, override val lastErrorDetail: String?, val progress: EnrollmentUi,
    ) : Snapshot

    data class Enrolled(
        override val lastError: String?, override val lastErrorDetail: String?, val managed: ManagedUi,
    ) : Snapshot

    data class Unenrolling(
        override val lastError: String?, override val lastErrorDetail: String?, val managed: ManagedUi,
    ) : Snapshot

    data class Wiped(
        override val lastError: String? = null, override val lastErrorDetail: String? = null,
    ) : Snapshot
}

object SnapshotParser {
    fun parse(json: String): Snapshot {
        val root = parseJsonObject(json) ?: return Snapshot.Unenrolled(lastError = "invalid_snapshot")
        val common = root.optJSONObject("common") ?: JSONObject()
        val error = stringOrNull(common, "last_error")
        val detail = stringOrNull(common, "last_error_detail")
        return when (root.optString("state")) {
            "unenrolled" -> Snapshot.Unenrolled(error, detail)
            "enrolling" -> Snapshot.Enrolling(error, detail, parseEnrollment(root.optJSONObject("progress") ?: JSONObject()))
            "enrolled" -> Snapshot.Enrolled(error, detail, parseManaged(root.optJSONObject("managed") ?: JSONObject()))
            "unenrolling" -> Snapshot.Unenrolling(error, detail, parseManaged(root.optJSONObject("managed") ?: JSONObject()))
            "wiped" -> Snapshot.Wiped(error, detail)
            else -> Snapshot.Unenrolled(lastError = "invalid_snapshot")
        }
    }

    private fun parseManaged(obj: JSONObject): ManagedUi = ManagedUi(
        serverUrl = stringOrNull(obj, "server_url"),
        tenantName = stringOrNull(obj, "tenant_name"),
        tenantId = stringOrNull(obj, "tenant_id"),
        deviceId = stringOrNull(obj, "device_id"),
        mode = stringOrNull(obj, "mode"),
        lastSyncAt = stringOrNull(obj, "last_sync_at"),
        syncInProgress = obj.optBoolean("sync_in_progress", false),
        userUnenrollAllowed = obj.optBoolean("user_unenroll_allowed", true),
        desired = parseDeclarations(obj.optJSONArray("desired")),
        declarations = parseDeclarations(obj.optJSONArray("declarations")),
        deviceKey = obj.optJSONObject("device_key")?.let {
            DeviceKeyUi(alias = stringOrNull(it, "alias"), backing = stringOrNull(it, "backing"))
        },
    )

    private fun parseEnrollment(obj: JSONObject): EnrollmentUi = EnrollmentUi(
        flow = stringOrNull(obj, "flow"),
        step = stringOrNull(obj, "step"),
        mode = stringOrNull(obj, "mode"),
        userCode = stringOrNull(obj, "user_code"),
        authorizationUrl = stringOrNull(obj, "authorization_url"),
        discovery = obj.optJSONObject("discovery")?.let(::parseDiscovery),
    )

    private fun parseDeclarations(array: JSONArray?): List<DeclarationUi> =
        array?.let { list ->
            (0 until list.length()).mapNotNull { index ->
                val item = list.optJSONObject(index) ?: return@mapNotNull null
                val id = stringOrNull(item, "id") ?: return@mapNotNull null
                DeclarationUi(
                    id, stringOrNull(item, "token") ?: "", stringOrNull(item, "state") ?: "unknown",
                    stringOrNull(item, "error"),
                )
            }
        } ?: emptyList()

    private fun parseDiscovery(obj: JSONObject): DiscoveryUi = DiscoveryUi(
        tenantName = stringOrNull(obj, "tenant_name"),
        tenantId = stringOrNull(obj, "tenant_id"),
        serverUrl = stringOrNull(obj, "server_url"),
        domain = stringOrNull(obj, "domain"),
        supportedModes = stringList(obj.optJSONArray("supported_modes")),
    )

    private fun stringList(array: JSONArray?): List<String> =
        array?.let { list ->
            (0 until list.length()).mapNotNull { index -> list.optString(index, "").takeIf { it.isNotBlank() } }
        } ?: emptyList()

    private fun stringOrNull(obj: JSONObject, vararg keys: String): String? =
        keys.firstNotNullOfOrNull { key ->
            if (!obj.has(key) || obj.isNull(key)) null
            else (obj.opt(key) as? String)?.takeIf { it.isNotBlank() }
        }
}
