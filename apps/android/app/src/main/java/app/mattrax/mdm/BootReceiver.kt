package app.mattrax.mdm

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        when (intent.action) {
            Intent.ACTION_BOOT_COMPLETED, "android.intent.action.QUICKBOOT_POWERON" -> {
                MdmService.dispatchEvent(context, "boot_completed")
            }
            Intent.ACTION_MY_PACKAGE_REPLACED -> {
                MdmService.dispatchEvent(context, "package_changed", context.packageName)
            }
        }
    }
}
