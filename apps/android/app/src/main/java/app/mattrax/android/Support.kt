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

/**
 * Platform-side memory of Android objects a DPM command created so release can
 * undo exactly those effects. Not engine policy state.
 */
class EffectLedger(context: Context) {
    private val prefs = context.applicationContext.getSharedPreferences("dpm_effect_ledger", Context.MODE_PRIVATE)

    fun get(key: String): String? = prefs.getString(key, null)

    fun set(key: String, value: String?) {
        prefs.edit().apply { if (value == null) remove(key) else putString(key, value) }.apply()
    }

    companion object {
        fun key(scope: String, setting: String): String = "$scope:$setting"
    }
}
