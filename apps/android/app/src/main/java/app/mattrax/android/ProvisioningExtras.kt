package app.mattrax.android
import android.app.admin.DeviceAdminReceiver
import android.app.admin.DevicePolicyManager
import android.content.Intent
object ProvisioningExtras {
    val KEYS: List<String> = listOf("server", "token", "ca", "mode")
    fun extract(values: Map<String, String?>): Map<String, String> =
        KEYS.mapNotNull { key -> values[key]?.takeIf { it.isNotBlank() }?.let { key to it } }.toMap()
}
object ProvisioningIntentExtractor {
    fun extract(intent: Intent?): Map<String, String> {
        if (intent == null) return emptyMap()
        val values = HashMap<String, String?>()
        for (key in ProvisioningExtras.KEYS) intent.getStringExtra(key)?.let { values[key] = it }
        for (extra in listOf(DevicePolicyManager.EXTRA_PROVISIONING_ADMIN_EXTRAS_BUNDLE, DeviceAdminReceiver.EXTRA_TRANSFER_OWNERSHIP_ADMIN_EXTRAS_BUNDLE)) {
            val bundle = intent.getBundleExtra(extra) ?: continue
            for (key in ProvisioningExtras.KEYS) if (values[key] == null) bundle.getString(key)?.let { values[key] = it }
        }
        return ProvisioningExtras.extract(values)
    }
}
