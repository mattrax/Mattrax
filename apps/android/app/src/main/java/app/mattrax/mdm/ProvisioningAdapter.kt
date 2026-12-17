package app.mattrax.mdm

import android.app.admin.DevicePolicyManager
import android.content.ActivityNotFoundException
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.os.Bundle
import org.json.JSONObject

object ProvisioningAdapter {
    fun startProvisioning(context: Context, json: String): String {
        val request = parseJsonObject(json) ?: return unsupported("invalid_request")
        val role = ManagementRole.resolve(context)
        if (role != ManagementRole.NONE) {
            return result(true, "already_provisioned" to true, "mode" to role)
        }
        val action = request.optString("action", "")
        val mode = request.optString("mode", request.optString("provisioning_mode", "")).ifBlank {
            if (action == "work_profile" || action == "device_owner") action else return unsupported("mode_required")
        }
        if (mode == "device_owner") return unsupported("device_owner_requires_provisioning")
        if (mode != "work_profile") return unsupported("unknown_mode")
        val dpm = context.getSystemService(DevicePolicyManager::class.java)
            ?: return unsupported("provisioning_unavailable")
        val allowed = try {
            dpm.isProvisioningAllowed(DevicePolicyManager.ACTION_PROVISION_MANAGED_PROFILE)
        } catch (_: Throwable) {
            false
        }
        if (!allowed) return unsupported("provisioning_not_allowed")
        val admin = ComponentName(context, MdmDeviceAdminReceiver::class.java)
        val intent = Intent(DevicePolicyManager.ACTION_PROVISION_MANAGED_PROFILE).apply {
            putExtra(DevicePolicyManager.EXTRA_PROVISIONING_DEVICE_ADMIN_COMPONENT_NAME, admin)
            val values = ProvisioningExtras.extract(mapOf(
                "server" to firstString(request, "server", "server_url"),
                "token" to firstString(request, "token"),
                "ca" to firstString(request, "ca", "ca_pin"),
                "mode" to mode,
            ))
            if (values.isNotEmpty()) {
                val extras = Bundle()
                for ((key, value) in values) extras.putString(key, value)
                putExtra(DevicePolicyManager.EXTRA_PROVISIONING_ADMIN_EXTRAS_BUNDLE, extras)
            }
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        return try {
            context.startActivity(intent)
            result(true, "mode" to "work_profile", "launched" to true)
        } catch (_: ActivityNotFoundException) {
            unsupported("provisioning_activity_unavailable")
        } catch (_: SecurityException) {
            unsupported("provisioning_not_allowed")
        } catch (_: Throwable) {
            unsupported("provisioning_launch_failed")
        }
    }

    private fun result(ok: Boolean, vararg values: Pair<String, Any?>): String =
        JSONObject().put("ok", ok).apply {
            for ((key, value) in values) put(key, value)
        }.toString()

    private fun unsupported(reason: String): String =
        result(false, "unsupported" to true, "reason" to reason)
}