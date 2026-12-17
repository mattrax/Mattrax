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
        val request = try {
            JSONObject(json)
        } catch (_: Exception) {
            return JSONObject()
                .put("ok", false)
                .put("unsupported", true)
                .put("reason", "invalid_request")
                .toString()
        }
        val role = ManagementRole.resolve(context)
        if (role != ManagementRole.NONE) {
            return JSONObject()
                .put("ok", true)
                .put("already_provisioned", true)
                .put("mode", role)
                .toString()
        }
        val action = request.optString("action", "")
        val mode = request.optString("mode", request.optString("provisioning_mode", "")).ifBlank {
            if (action == "work_profile" || action == "device_owner") action else {
                return JSONObject()
                    .put("ok", false)
                    .put("unsupported", true)
                    .put("reason", "mode_required")
                    .toString()
            }
        }
        if (mode == "device_owner") {
            return unsupported("device_owner_requires_provisioning")
        }
        if (mode != "work_profile") {
            return unsupported("unknown_mode")
        }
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
            putExtra(DevicePolicyManager.EXTRA_PROVISIONING_DEVICE_ADMIN_PACKAGE_NAME, context.packageName)
            val extras = Bundle()
            val values = mapOf(
                "server" to firstString(request, "server", "server_url"),
                "token" to firstString(request, "token"),
                "ca" to firstString(request, "ca", "ca_pin"),
                "mode" to mode,
            )
            for (key in ProvisioningExtras.KEYS) {
                val value = values[key]
                if (!value.isNullOrBlank()) extras.putString(key, value)
            }
            if (extras.size() > 0) {
                putExtra(DevicePolicyManager.EXTRA_PROVISIONING_ADMIN_EXTRAS_BUNDLE, extras)
            }
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        return try {
            context.startActivity(intent)
            JSONObject()
                .put("ok", true)
                .put("mode", "work_profile")
                .put("launched", true)
                .toString()
        } catch (_: ActivityNotFoundException) {
            unsupported("provisioning_activity_unavailable")
        } catch (_: SecurityException) {
            unsupported("provisioning_not_allowed")
        } catch (_: Throwable) {
            unsupported("provisioning_launch_failed")
        }
    }

    private fun firstString(obj: JSONObject, vararg keys: String): String? {
        for (key in keys) {
            val value = obj.optString(key, "")
            if (value.isNotBlank()) return value
        }
        return null
    }

    private fun unsupported(reason: String): String =
        JSONObject()
            .put("ok", false)
            .put("unsupported", true)
            .put("reason", reason)
            .toString()
}
