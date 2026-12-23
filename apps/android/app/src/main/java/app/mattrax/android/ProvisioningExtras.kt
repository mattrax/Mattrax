package app.mattrax.android

import android.app.admin.DeviceAdminReceiver
import android.app.admin.DevicePolicyManager
import android.content.Intent

/**
 * Pure helper for the provisioning extras Android passes to a DPC. Kept free
 * of Android imports so unit tests can exercise the allow-list directly.
 */
object ProvisioningExtras {
    val KEYS: List<String> = listOf("url", "server", "token", "key", "mode")

    fun extract(values: Map<String, String?>): Map<String, String> =
        KEYS.mapNotNull { key -> values[key]?.takeIf { it.isNotBlank() }?.let { key to it } }.toMap()
}

/** Reads the allow-listed provisioning extras from Android intents and bundles. */
object ProvisioningIntentExtractor {
    fun extract(intent: Intent?): Map<String, String> {
        if (intent == null) return emptyMap()
        val values = HashMap<String, String?>()
        for (key in ProvisioningExtras.KEYS) intent.getStringExtra(key)?.let { values[key] = it }
        for (extra in listOf(
            DevicePolicyManager.EXTRA_PROVISIONING_ADMIN_EXTRAS_BUNDLE,
            DeviceAdminReceiver.EXTRA_TRANSFER_OWNERSHIP_ADMIN_EXTRAS_BUNDLE,
        )) {
            val bundle = intent.getBundleExtra(extra) ?: continue
            for (key in ProvisioningExtras.KEYS) {
                if (values[key] == null) bundle.getString(key)?.let { values[key] = it }
            }
        }
        return ProvisioningExtras.extract(values)
    }
}
