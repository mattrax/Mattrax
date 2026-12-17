package app.mattrax.mdm

import android.app.admin.DevicePolicyManager
import android.content.Context

object ManagementRole {
    const val DEVICE_OWNER = "device_owner"
    const val WORK_PROFILE = "work_profile"
    const val NONE = "none"

    fun resolve(context: Context): String {
        return try {
            val dpm = context.getSystemService(DevicePolicyManager::class.java) ?: return NONE
            when {
                dpm.isDeviceOwnerApp(context.packageName) -> DEVICE_OWNER
                dpm.isProfileOwnerApp(context.packageName) -> WORK_PROFILE
                else -> NONE
            }
        } catch (_: Throwable) {
            NONE
        }
    }
}
