package app.mattrax.mdm

import android.content.Context

/**
 * Capability-gated Google adapter. No Google Play Services class is referenced
 * or loaded unless Play Services is installed and the integration is enabled
 * in configuration. When disabled or unavailable the failure is explicit.
 */
object GoogleAdapter {
    fun handle(context: Context, json: String): String {
        val request = parseJsonObject(json) ?: return errorJson("invalid_request", "request is not valid JSON")
        val packageManager = context.packageManager
        if (!PlatformBridge.isPackageInstalled(packageManager, "com.google.android.gms")) {
            return errorJson(
                "play_services_missing",
                "Google Play Services is not installed on this device; deploy a self-hosted APK instead",
            )
        }
        val action = request.optString("action", "")
        if ((action == "install" || action == "install_app") &&
            !PlatformBridge.isPackageInstalled(packageManager, "com.android.vending")
        ) {
            return errorJson("play_store_missing", "Google Play Store is not installed on this device")
        }
        val config = request.optJSONObject("config")
        val enabled = request.optBoolean("enabled", false) || request.optBoolean("adapter_enabled", false) ||
            request.optBoolean("configured", false) || config?.optBoolean("enabled", false) == true ||
            config?.optBoolean("configured", false) == true
        if (!enabled) {
            return errorJson(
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
        } ?: return errorJson("unsupported_api", "Google EMM backend is not packaged in this build")
        return try {
            val method = backend.getMethod("handle", Context::class.java, String::class.java)
            method.invoke(null, context, json) as? String
                ?: errorJson("unsupported_api", "Google adapter returned no result")
        } catch (_: Throwable) {
            errorJson("unsupported_api", "Google adapter failed")
        }
    }
}