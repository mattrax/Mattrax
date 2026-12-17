package app.mattrax.mdm

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller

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
