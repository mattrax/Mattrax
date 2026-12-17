package app.mattrax.mdm

import android.app.admin.DeviceAdminReceiver
import android.app.admin.DevicePolicyManager
import android.content.Intent
import android.os.Bundle

/** Reads the allow-listed provisioning extras from Android intents and bundles. */
object ProvisioningIntentExtractor {
    fun extract(intent: Intent?): Map<String, String> {
        if (intent == null) return emptyMap()
        val values = HashMap<String?, String?>()
        for (key in ProvisioningExtras.KEYS) {
            if (intent.hasExtra(key)) {
                val value = intent.extras?.get(key) as? String
                if (value != null) values[key] = value
            }
        }
        val bundleExtras = listOf(
            DevicePolicyManager.EXTRA_PROVISIONING_ADMIN_EXTRAS_BUNDLE,
            DeviceAdminReceiver.EXTRA_TRANSFER_OWNERSHIP_ADMIN_EXTRAS_BUNDLE,
        )
        for (extra in bundleExtras) {
            val bundle: Bundle? = intent.getBundleExtra(extra)
            if (bundle != null) {
                for (key in ProvisioningExtras.KEYS) {
                    @Suppress("DEPRECATION")
                    val value = bundle.get(key) as? String
                    if (value != null && values[key] == null) values[key] = value
                }
            }
        }
        return ProvisioningExtras.extract(values)
    }
}
