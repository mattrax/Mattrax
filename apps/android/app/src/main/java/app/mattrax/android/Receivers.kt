package app.mattrax.android

import android.app.admin.DeviceAdminReceiver
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller

class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        when (intent.action) {
            Intent.ACTION_BOOT_COMPLETED, "android.intent.action.QUICKBOOT_POWERON" ->
                MdmService.dispatchEvent(context, "boot_completed")
            Intent.ACTION_MY_PACKAGE_REPLACED ->
                MdmService.dispatchEvent(context, "package_changed", context.packageName)
        }
    }
}

class MdmDeviceAdminReceiver : DeviceAdminReceiver() {
    override fun onEnabled(context: Context, intent: Intent) = MdmService.start(context)
    override fun onDisabled(context: Context, intent: Intent) { EngineHost.onEvent(context, "profile_changed") }

    override fun onProfileProvisioningComplete(context: Context, intent: Intent) {
        val extras = ProvisioningIntentExtractor.extract(intent)
        if (extras.isNotEmpty()) MdmService.submitIntent(context, EnrollmentIntents.enrollProvisioning(extras))
        MdmService.dispatchEvent(context, "profile_changed")
    }
}

class InstallResultReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != PackageInstallerAdapter.ACTION_INSTALL_STATUS) return
        val status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)
        if (status == PackageInstaller.STATUS_PENDING_USER_ACTION) {
            @Suppress("DEPRECATION")
            val confirmIntent = intent.getParcelableExtra<Intent>(Intent.EXTRA_INTENT) ?: return
            try {
                confirmIntent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                context.startActivity(confirmIntent)
            } catch (_: Throwable) {
                // The user can retry the install command.
            }
            return
        }
        if (status == PackageInstaller.STATUS_SUCCESS) {
            val packageName = intent.getStringExtra(PackageInstallerAdapter.EXTRA_PACKAGE_NAME)
            EngineHost.onEvent(context, "package_changed", packageName?.ifBlank { null })
        }
    }
}
