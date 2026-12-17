package app.mattrax.mdm

import android.app.admin.DeviceAdminReceiver
import android.app.admin.DevicePolicyManager
import android.content.Intent

/** Reads the allow-listed provisioning extras from Android intents and bundles. */
object ProvisioningIntentExtractor {
    fun extract(intent: Intent?): Map<String, String> {
        if (intent == null) return emptyMap()
        val values = HashMap<String, String?>()
        for (key in ProvisioningExtras.KEYS) {
            intent.getStringExtra(key)?.let { values[key] = it }
        }
        for (extra in listOf(
            DevicePolicyManager.EXTRA_PROVISIONING_ADMIN_EXTRAS_BUNDLE,
            DeviceAdminReceiver.EXTRA_TRANSFER_OWNERSHIP_ADMIN_EXTRAS_BUNDLE,
        )) {
            val bundle = intent.getBundleExtra(extra) ?: continue
            for (key in ProvisioningExtras.KEYS) {
                val value = bundle.getString(key)
                if (value != null && values[key] == null) values[key] = value
            }
        }
        return ProvisioningExtras.extract(values)
    }
}
