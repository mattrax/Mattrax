package app.mattrax.android

import android.app.admin.DevicePolicyManager
import android.content.Context
import org.json.JSONObject

internal fun parseJsonObject(raw: String): JSONObject? = try { JSONObject(raw) } catch (_: Exception) { null }

internal fun firstString(obj: JSONObject, vararg keys: String): String? =
    keys.firstNotNullOfOrNull { key -> obj.optString(key, "").takeIf { it.isNotBlank() } }

internal fun errorJson(code: String, message: String, unsupported: Boolean? = null): String =
    JSONObject().put("ok", false).apply { if (unsupported != null) put("unsupported", unsupported) }
        .put("code", code).put("message", message).toString()

object ManagementRole {
    const val DEVICE_OWNER = "device_owner"
    const val WORK_PROFILE = "work_profile"
    const val NONE = "none"

    fun resolve(context: Context): String = try {
        val dpm = context.getSystemService(DevicePolicyManager::class.java) ?: return NONE
        when {
            dpm.isDeviceOwnerApp(context.packageName) -> DEVICE_OWNER
            dpm.isProfileOwnerApp(context.packageName) -> WORK_PROFILE
            else -> NONE
        }
    } catch (_: Throwable) { NONE }
}
