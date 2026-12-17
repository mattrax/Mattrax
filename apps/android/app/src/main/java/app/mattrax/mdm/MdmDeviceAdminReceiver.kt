package app.mattrax.mdm

import android.app.admin.DeviceAdminReceiver
import android.content.Context
import android.content.Intent

class MdmDeviceAdminReceiver : DeviceAdminReceiver() {
    override fun onEnabled(context: Context, intent: Intent) {
        MdmService.start(context)
    }

    override fun onDisabled(context: Context, intent: Intent) {
        EngineHost.onEvent(context, "profile_changed")
    }

    override fun onProfileProvisioningComplete(context: Context, intent: Intent) {
        val extras = ProvisioningIntentExtractor.extract(intent)
        if (extras.isNotEmpty()) {
            MdmService.submitIntent(context, EnrollmentIntents.enrollProvisioning(extras))
        }
        MdmService.dispatchEvent(context, "profile_changed")
    }
}
