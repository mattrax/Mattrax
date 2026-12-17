package app.mattrax.mdm

import android.content.Context
import org.json.JSONObject

/**
 * Capability-gated Google adapter. No Google Play Services class is referenced
 * or loaded unless Play Services is installed and the integration is enabled
 * in configuration. When disabled or unavailable the failure is explicit.
 */
object GoogleAdapter {
    fun handle(context: Context, json: String): String {
        val request = try {
            JSONObject(json)
        } catch (_: Exception) {
            return error("invalid_request", "request is not valid JSON")
        }
        val packageManager = context.packageManager
        val hasPlayServices = PlatformBridge.isPackageInstalled(packageManager, "com.google.android.gms")
        if (!hasPlayServices) {
            return error(
                "play_services_missing",
                "Google Play Services is not installed on this device; deploy a self-hosted APK instead",
            )
        }
        val action = request.optString("action", "")
        val hasPlayStore = PlatformBridge.isPackageInstalled(packageManager, "com.android.vending")
        if ((action == "install" || action == "install_app") && !hasPlayStore) {
            return error("play_store_missing", "Google Play Store is not installed on this device")
        }
        val config = request.optJSONObject("config")
        val enabled = request.optBoolean("enabled", false) ||
            request.optBoolean("adapter_enabled", false) ||
            request.optBoolean("configured", false) ||
            config?.optBoolean("enabled", false) == true ||
            config?.optBoolean("configured", false) == true
        if (!enabled) {
            return error(
                "managed_google_play_unavailable",
                "Managed Google Play integration is not configured and enabled",
            )
        }
        // Only after capability and configuration checks do we touch the
        // optional isolated backend class, if a build includes one.
        val backend = try {
            Class.forName("app.mattrax.mdm.google.PlayEmmBackend")
        } catch (_: Throwable) {
            null
        } ?: return error(
            "unsupported_api",
            "Google EMM backend is not packaged in this build",
        )
        return try {
            val method = backend.getMethod("handle", Context::class.java, String::class.java)
            val result = method.invoke(null, context, json) as? String
                ?: return error("unsupported_api", "Google adapter returned no result")
            result
        } catch (_: Throwable) {
            error("unsupported_api", "Google adapter failed")
        }
    }

    private fun error(code: String, message: String): String =
        JSONObject()
            .put("ok", false)
            .put("code", code)
            .put("message", message)
            .toString()
}
