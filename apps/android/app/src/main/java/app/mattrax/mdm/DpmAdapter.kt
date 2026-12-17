// Legacy DPM password/cross-profile/encryption APIs remain required for API 30
// compatibility and preserve the registry's per-setting semantics.
@file:Suppress("DEPRECATION")

package app.mattrax.mdm

import android.app.admin.DevicePolicyManager
import android.app.admin.FreezePeriod
import android.app.admin.SystemUpdatePolicy
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.ProxyInfo
import android.net.Uri
import android.net.wifi.WifiManager
import android.net.wifi.WifiNetworkSuggestion
import android.os.Build
import android.os.Bundle
import android.os.UserManager
import android.provider.Settings
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import java.time.MonthDay
import java.util.Base64

/**
 * Executes typed DPM commands from the Rust engine. This adapter translates
 * registry settings into DevicePolicyManager calls and returns stable error
 * codes. It contains no policy merge or evaluation logic.
 */
object DpmAdapter {
    private class Outcome(
        private val ok: Boolean,
        private val observed: Any? = null,
        private val code: String? = null,
        private val message: String? = null,
    ) {
        fun toJson(): String = if (ok) {
            JSONObject().put("ok", true).put("observed", JSONObject.wrap(observed) ?: JSONObject.NULL).toString()
        } else {
            JSONObject().put("ok", false).put("code", code ?: "operation_failed")
                .put("message", message ?: "operation failed").toString()
        }

        companion object {
            fun ok(observed: Any? = null): Outcome = Outcome(true, observed)
            fun err(code: String, message: String): Outcome = Outcome(false, null, code, message)
        }
    }

    private val DEVICE_OWNER_SETTINGS = setOf(
        "statusBarDisabled", "bluetoothDisabled", "connectivity.bluetoothDisabled", "wifiDisabled",
        "connectivity.wifiDisabled", "tetheringDisabled", "workProfile.crossProfileDataSharingDisabled",
        "updates.freezePeriods", "updates.installWindow", "kiosk.allowedPackages", "kiosk.lockTask", "vpn.alwaysOn",
        "delegatedGrants",
    )
    private val PROFILE_OWNER_SETTINGS = setOf(
        "workProfile.passwordQuality", "workProfile.passwordExpirationTimeout",
        "workProfile.maximumFailedPasswordsForWipe",
    )

    fun apply(commandJson: String): String = handle(commandJson, release = false)

    fun release(commandJson: String): String = handle(commandJson, release = true)

    private fun handle(commandJson: String, release: Boolean): String {
        val command = try {
            JSONObject(commandJson)
        } catch (_: JSONException) {
            return Outcome.err("invalid_request", "command is not valid JSON").toJson()
        }
        val context = AppContext.require()
        val setting = command.optString("setting", "")
        if (setting.isBlank()) {
            return Outcome.err("invalid_request", "missing setting").toJson()
        }
        val scope = command.optString("scope", "")
        if (scope != "device" && scope != "profile") {
            return Outcome.err("invalid_request", "scope must be device or profile").toJson()
        }
        val role = ManagementRole.resolve(context)
        if (role == ManagementRole.NONE) {
            return Outcome.err("unsupported_scope", "device has no device owner or profile owner role").toJson()
        }
        if (role == ManagementRole.WORK_PROFILE && scope == "device") {
            return Outcome.err("unsupported_scope", "device scope requires device owner").toJson()
        }
        if (!release && (!command.has("value") || command.isNull("value"))) {
            return Outcome.err("invalid_request", "missing value").toJson()
        }
        val restore = release && command.has("restore") && !command.isNull("restore")
        val value = if (!release || restore) command.opt(if (release) "restore" else "value") else JSONObject.NULL
        val effectiveRelease = release && !restore
        return try {
            execute(context, setting, scope, value, effectiveRelease, role).toJson()
        } catch (error: SecurityException) {
            Outcome.err("unsupported_scope", error.message ?: "permission denied by DevicePolicyManager").toJson()
        } catch (error: PackageManager.NameNotFoundException) {
            Outcome.err("invalid_value", "package not found").toJson()
        } catch (error: IllegalArgumentException) {
            Outcome.err("invalid_value", error.message ?: "invalid value").toJson()
        } catch (error: JSONException) {
            Outcome.err("invalid_value", error.message ?: "invalid JSON value").toJson()
        } catch (error: Throwable) {
            Outcome.err("operation_failed", error.message ?: "DPM operation failed").toJson()
        }
    }

    private fun execute(context: Context, setting: String, scope: String, value: Any?, release: Boolean, role: String): Outcome {
        val dpm = context.getSystemService(DevicePolicyManager::class.java)
            ?: return Outcome.err("unsupported_api", "DevicePolicyManager unavailable")
        val admin = ComponentName(context, MdmDeviceAdminReceiver::class.java)
        val ledger = EffectLedger(context)
        val ledgerKey = EffectLedger.key(scope, setting)
        if (setting in DEVICE_OWNER_SETTINGS && role != ManagementRole.DEVICE_OWNER) {
            return Outcome.err("unsupported_scope", "setting requires device owner")
        }
        if (setting in PROFILE_OWNER_SETTINGS && role != ManagementRole.WORK_PROFILE) {
            return Outcome.err("unsupported_scope", "setting requires profile owner")
        }

        when (setting) {
            "cameraDisabled" -> {
                val disabled = !release && bool(value, "cameraDisabled")
                dpm.setCameraDisabled(admin, disabled)
                val observed = try { dpm.getCameraDisabled(admin) } catch (_: Throwable) { disabled }
                return ok("camera_disabled" to observed)
            }
            "statusBarDisabled" -> {
                val disabled = !release && bool(value, "statusBarDisabled")
                if (!dpm.setStatusBarDisabled(admin, disabled)) return Outcome.err("operation_failed", "status bar could not be changed")
                return ok("status_bar_disabled" to disabled)
            }
            "usbFileTransferDisabled", "connectivity.usbFileTransferDisabled" -> {
                val disabled = !release && bool(value, "usbFileTransferDisabled")
                return applyUsbFileTransfer(dpm, admin, disabled, role)
            }
            "bluetoothDisabled", "connectivity.bluetoothDisabled" -> {
                val disabled = !release && bool(value, "bluetoothDisabled")
                applyRestriction(dpm, admin, UserManager.DISALLOW_BLUETOOTH, disabled)
                return ok("bluetooth_disabled" to restrictionActive(dpm, admin, UserManager.DISALLOW_BLUETOOTH))
            }
            "wifiDisabled", "connectivity.wifiDisabled" -> {
                val disabled = !release && bool(value, "wifiDisabled")
                return applyWifiDisabled(dpm, admin, disabled)
            }
            "tetheringDisabled" -> {
                val disabled = !release && bool(value, "tetheringDisabled")
                applyRestriction(dpm, admin, UserManager.DISALLOW_CONFIG_TETHERING, disabled)
                if (Build.VERSION.SDK_INT >= 33) applyRestriction(dpm, admin, "no_wifi_tethering", disabled)
                return ok("tethering_disabled" to restrictionActive(dpm, admin, UserManager.DISALLOW_CONFIG_TETHERING))
            }
            "keyguardDisabledFeatures" -> {
                val flags = if (release) 0 else
                    DpmPureParsers.keyguardFeatureMask(strList(value, "keyguardDisabledFeatures"))
                        ?: return Outcome.err("invalid_value", "unknown keyguard feature")
                dpm.setKeyguardDisabledFeatures(admin, flags)
                return ok("keyguard_disabled_features" to dpm.getKeyguardDisabledFeatures(admin))
            }
            "biometrics.disabled" -> {
                val disabled = !release && bool(value, "biometrics.disabled")
                val mask = DpmPureParsers.keyguardBiometricMask()
                val current = dpm.getKeyguardDisabledFeatures(admin)
                val next = if (disabled) current or mask else current and mask.inv()
                dpm.setKeyguardDisabledFeatures(admin, next)
                return ok("biometrics_disabled" to ((dpm.getKeyguardDisabledFeatures(admin) and mask) != 0))
            }
            "passwords.quality", "workProfile.passwordQuality" ->
                return applyPasswordQuality(dpm, admin, value, release, setting)
            "passwords.minimumLength" -> {
                dpm.setPasswordMinimumLength(admin, if (release) 0 else intValue(value, setting))
                return ok("password_minimum_length" to dpm.getPasswordMinimumLength(admin))
            }
            "passwords.expirationTimeout", "workProfile.passwordExpirationTimeout" ->
                return applyPasswordExpiration(dpm, admin, value, release, setting)
            "passwords.historyLength" -> {
                dpm.setPasswordHistoryLength(admin, if (release) 0 else intValue(value, setting))
                return ok("password_history_length" to dpm.getPasswordHistoryLength(admin))
            }
            "passwords.maxFailedAttempts", "storage.failedPasswordWipe",
            "workProfile.maximumFailedPasswordsForWipe" -> {
                dpm.setMaximumFailedPasswordsForWipe(admin, if (release) 0 else intValue(value, setting))
                return ok("maximum_failed_passwords_for_wipe" to dpm.getMaximumFailedPasswordsForWipe(admin))
            }
            "workProfile.crossProfileDataSharingDisabled" -> {
                val disabled = !release && bool(value, "workProfile.crossProfileDataSharingDisabled")
                applyRestriction(dpm, admin, UserManager.DISALLOW_CROSS_PROFILE_COPY_PASTE, disabled)
                applyRestriction(dpm, admin, UserManager.DISALLOW_SHARE_INTO_MANAGED_PROFILE, disabled)
                dpm.setCrossProfileCallerIdDisabled(admin, disabled)
                dpm.setCrossProfileContactsSearchDisabled(admin, disabled)
                dpm.setBluetoothContactSharingDisabled(admin, disabled)
                return ok("cross_profile_data_sharing_disabled" to disabled)
            }
            "encryptionPolicy" -> {
                if (release) return Outcome.err("unsupported_setting", "encryptionPolicy cannot be released")
                val policy = str(value, "encryptionPolicy")
                if (policy != "ENABLED" && policy != "REQUIRED") return Outcome.err("invalid_value", "unknown encryption policy")
                val status = dpm.setStorageEncryption(admin, true)
                if (status == DevicePolicyManager.ENCRYPTION_STATUS_UNSUPPORTED) return Outcome.err("unsupported_api", "storage encryption is not supported")
                return ok("storage_encryption_status" to status)
            }
            "storage.disableDownload" -> {
                val disabled = !release && bool(value, "storage.disableDownload")
                applyRestriction(dpm, admin, UserManager.DISALLOW_INSTALL_UNKNOWN_SOURCES, disabled)
                return ok("downloads_disabled" to restrictionActive(dpm, admin, UserManager.DISALLOW_INSTALL_UNKNOWN_SOURCES))
            }
            "appRestrictions" -> {
                val desired = if (release) emptyMap() else parseAppRestrictions(value)
                    ?: return Outcome.err("invalid_value", "appRestrictions expects an object keyed by package")
                val previousPackages = parseStringArray(ledger.get(ledgerKey)).toSet()
                val desiredPackages = desired.keys
                for (pkg in previousPackages - desiredPackages) dpm.setApplicationRestrictions(admin, pkg, Bundle())
                for ((pkg, bundle) in desired) dpm.setApplicationRestrictions(admin, pkg, bundle)
                if (release) ledger.remove(ledgerKey)
                else ledger.put(ledgerKey, JSONArray(desiredPackages.toList()).toString())
                return ok("packages" to desiredPackages.sorted())
            }
            "allowedApps" -> {
                val allow = if (release) null else strList(value, setting)
                val packages = launchablePackages(context)
                val previous = parseStringArray(ledger.get(ledgerKey))
                if (allow == null) {
                    val unsuspend = previous.filter { packageInstalled(context, it) }
                    if (unsuspend.isNotEmpty()) dpm.setPackagesSuspended(admin, unsuspend.toTypedArray(), false)
                    ledger.remove(ledgerKey)
                    return ok("suspended" to emptyList<String>())
                }
                if (allow.any { !DpmPureParsers.validPackageName(it) }) return Outcome.err("invalid_value", "allowedApps contains an invalid package name")
                val allowSet = allow.toSet()
                val suspended = packages.filter { it !in allowSet }.sorted()
                val toUnsuspend = (previous.toSet() - suspended.toSet()).filter { packageInstalled(context, it) }
                if (toUnsuspend.isNotEmpty()) dpm.setPackagesSuspended(admin, toUnsuspend.toTypedArray(), false)
                if (suspended.isNotEmpty() && dpm.setPackagesSuspended(admin, suspended.toTypedArray(), true).isNotEmpty()) return Outcome.err("operation_failed", "some packages could not be suspended")
                ledger.put(ledgerKey, JSONArray(suspended).toString())
                return ok("suspended" to suspended)
            }
            "blockedApps" -> {
                val desired = if (release) emptyList() else strList(value, setting)
                if (desired.any { !DpmPureParsers.validPackageName(it) }) return Outcome.err("invalid_value", "blockedApps contains an invalid package name")
                val previous = parseStringArray(ledger.get(ledgerKey))
                val installed = desired.filter { packageInstalled(context, it) }.distinct()
                val toUnsuspend = (previous.toSet() - installed.toSet()).filter { packageInstalled(context, it) }
                if (toUnsuspend.isNotEmpty()) dpm.setPackagesSuspended(admin, toUnsuspend.toTypedArray(), false)
                if (installed.isNotEmpty() && dpm.setPackagesSuspended(admin, installed.toTypedArray(), true).isNotEmpty()) return Outcome.err("operation_failed", "some packages could not be suspended")
                if (release) ledger.remove(ledgerKey)
                else ledger.put(ledgerKey, JSONArray(installed).toString())
                return ok("blocked" to installed)
            }
            "permissions.deny", "permissions.grant" -> {
                val grant = setting == "permissions.grant"
                val entries = if (release) emptyList() else strList(value, setting)
                val previous = parseStringArray(ledger.get(ledgerKey))
                val desired = entries.toSet()
                for (entry in previous.filter { it !in desired }) {
                    val (pkg, permission) = permissionEntry(entry)
                    dpm.setPermissionGrantState(admin, pkg, permission, DevicePolicyManager.PERMISSION_GRANT_STATE_DEFAULT)
                }
                val state = if (grant) DevicePolicyManager.PERMISSION_GRANT_STATE_GRANTED
                else DevicePolicyManager.PERMISSION_GRANT_STATE_DENIED
                for (entry in entries) {
                    val (pkg, permission) = permissionEntry(entry)
                    if (!dpm.setPermissionGrantState(admin, pkg, permission, state)) return Outcome.err("operation_failed", "permission grant state was rejected")
                }
                if (release) ledger.remove(ledgerKey)
                else if (entries.isNotEmpty()) ledger.put(ledgerKey, JSONArray(entries).toString())
                return ok("entries" to entries)
            }
            "updates.freezePeriods" -> {
                val window = currentInstallWindow(dpm)
                if (release) {
                    return setUpdatePolicy(dpm, admin, window, emptyList(), SystemUpdatePolicy.createAutomaticInstallPolicy())
                }
                val periods = parseFreezePeriods(value)
                    ?: return Outcome.err("invalid_value", "updates.freezePeriods expects freeze periods")
                return setUpdatePolicy(dpm, admin, window, periods, SystemUpdatePolicy.createPostponeInstallPolicy())
            }
            "updates.installWindow" -> {
                val window = if (release) null else (
                    parseInstallWindow(value)
                        ?: return Outcome.err("invalid_value", "updates.installWindow expects start and end times")
                    )
                val freeze = dpm.getSystemUpdatePolicy()?.freezePeriods ?: emptyList()
                val fallback = if (freeze.isEmpty()) SystemUpdatePolicy.createAutomaticInstallPolicy()
                else SystemUpdatePolicy.createPostponeInstallPolicy()
                return setUpdatePolicy(dpm, admin, window, freeze, fallback)
            }
            "kiosk.allowedPackages" -> {
                val packages = if (release) emptyList() else strList(value, setting)
                if (packages.any { !DpmPureParsers.validPackageName(it) }) return Outcome.err("invalid_value", "kiosk.allowedPackages contains an invalid package name")
                val clean = packages.distinct().sorted()
                dpm.setLockTaskPackages(admin, clean.toTypedArray())
                return ok("lock_task_packages" to clean)
            }
            "kiosk.lockTask" -> {
                val enabled = !release && bool(value, "kiosk.lockTask")
                dpm.setLockTaskFeatures(admin, DevicePolicyManager.LOCK_TASK_FEATURE_NONE)
                return ok("lock_task" to enabled, "lock_task_features" to dpm.getLockTaskFeatures(admin))
            }
            "wifi.networks" -> {
                val networks = if (release) emptyList() else parseWifiNetworks(value)
                    ?: return Outcome.err("invalid_value", "wifi.networks expects network definitions")
                return applyWifiNetworks(context, networks)
            }
            "vpn.alwaysOn" -> {
                if (release) {
                    dpm.setAlwaysOnVpnPackage(admin, null, false)
                    return ok("vpn_package" to null)
                }
                val config = value as? JSONObject
                    ?: return Outcome.err("invalid_value", "vpn.alwaysOn expects an object")
                val pkg = config.optString("package", "").ifBlank { config.optString("package_name", "") }
                if (pkg.isBlank()) {
                    dpm.setAlwaysOnVpnPackage(admin, null, false)
                    return ok("vpn_package" to null)
                }
                if (!DpmPureParsers.validPackageName(pkg)) return Outcome.err("invalid_value", "invalid VPN package name")
                val lockdown = config.optBoolean("lockdown", false)
                val allowlist = config.optJSONArray("allowed_packages") ?: config.optJSONArray("allowedApps")
                if (allowlist != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    val packages = (0 until allowlist.length()).mapNotNull {
                        allowlist.optString(it, "").takeIf { item -> item.isNotBlank() }
                    }.toCollection(LinkedHashSet())
                    dpm.setAlwaysOnVpnPackage(admin, pkg, lockdown, packages)
                } else dpm.setAlwaysOnVpnPackage(admin, pkg, lockdown)
                return ok(
                    "vpn_package" to dpm.getAlwaysOnVpnPackage(admin),
                    "lockdown" to dpm.isAlwaysOnVpnLockdownEnabled(admin),
                )
            }
            "proxy.global" -> {
                if (release) {
                    dpm.setRecommendedGlobalProxy(admin, null)
                    return ok("proxy" to null)
                }
                val proxy = parseProxy(value)
                    ?: return Outcome.err("invalid_value", "proxy.global expects host and port or pac_url")
                dpm.setRecommendedGlobalProxy(admin, proxy)
                return ok("proxy_set" to true)
            }
            "certificates.caCertificates" -> {
                val certs = if (release) emptyList() else strList(value, setting)
                val decoded = certs.map { decodeCertificate(it)
                    ?: return Outcome.err("invalid_value", "invalid CA certificate") }
                val previous = parseStringArray(ledger.get(ledgerKey)).toSet()
                val desiredB64 = certs.toSet()
                for (old in previous - desiredB64) {
                    val bytes = decodeCertificate(old) ?: continue
                    if (dpm.hasCaCertInstalled(admin, bytes)) dpm.uninstallCaCert(admin, bytes)
                }
                for ((index, cert) in certs.withIndex()) {
                    val bytes = decoded[index]
                    if (!dpm.hasCaCertInstalled(admin, bytes) && !dpm.installCaCert(admin, bytes)) return Outcome.err("operation_failed", "CA certificate was rejected")
                }
                if (release) ledger.remove(ledgerKey)
                else ledger.put(ledgerKey, JSONArray(certs).toString())
                return ok("installed" to certs.size)
            }
            "delegatedGrants" -> {
                val grants = if (release) emptyMap() else parseDelegatedGrants(value)
                    ?: return Outcome.err("invalid_value", "delegatedGrants expects (package, scope) grants")
                val previous = parseDelegatedLedger(ledger.get(ledgerKey))
                for (pkg in previous.keys - grants.keys) dpm.setDelegatedScopes(admin, pkg, emptyList())
                for ((pkg, scopes) in grants) dpm.setDelegatedScopes(admin, pkg, scopes.sorted())
                if (release) ledger.remove(ledgerKey)
                else ledger.put(ledgerKey, JSONObject(grants.mapValues { it.value.toList() }).toString())
                return ok("grants" to grants.mapValues { it.value.sorted() })
            }
            "management.maximumSyncIntervalMinutes" -> {
                val minutes = if (release) 60L else asUInt(value)
                    ?: return Outcome.err("invalid_value", "management.maximumSyncIntervalMinutes expects an integer")
                if (minutes < 1) return Outcome.err("invalid_value", "interval must be positive")
                ScheduleAdapter.schedulePeriodicSync(context, minutes)
                return ok("maximum_sync_interval_minutes" to minutes)
            }
            "management.requireStrongBox" -> {
                val required = !release && bool(value, "management.requireStrongBox")
                if (required && !PlatformBridge.hasStrongBox(context.packageManager)) return Outcome.err("unsupported_api", "StrongBox is not available on this device")
                return ok("require_strongbox" to required)
            }
            "management.playIntegrityEnabled" -> {
                val enabled = !release && bool(value, "management.playIntegrityEnabled")
                if (enabled) {
                    if (!PlatformBridge.isPackageInstalled(context.packageManager, "com.google.android.gms")) return Outcome.err("play_services_missing", "Google Play Services is not installed")
                    return Outcome.err("unsupported_api", "Play Integrity integration is not enabled")
                }
                return ok("play_integrity_enabled" to false)
            }
            else -> return Outcome.err("unsupported_setting", "unknown setting")
        }
    }

    private fun ok(vararg values: Pair<String, Any?>): Outcome = Outcome.ok(mapOf(*values))

    private fun bool(value: Any?, name: String): Boolean =
        value as? Boolean ?: throw IllegalArgumentException("$name expects a boolean")

    private fun str(value: Any?, name: String): String =
        value as? String ?: throw IllegalArgumentException("$name expects a string")

    private fun strList(value: Any?, name: String): List<String> =
        asStringList(value) ?: throw IllegalArgumentException("$name expects a string array")

    private fun intValue(value: Any?, name: String): Int =
        (asUInt(value) ?: throw IllegalArgumentException("$name expects a non-negative integer"))
            .coerceAtMost(Int.MAX_VALUE.toLong()).toInt()

    private fun permissionEntry(entry: String): Pair<String, String> =
        DpmPureParsers.splitPackagePermission(entry)
            ?: throw IllegalArgumentException("invalid package.permission entry")

    private fun applyPasswordQuality(dpm: DevicePolicyManager, admin: ComponentName, value: Any?, release: Boolean, name: String): Outcome {
        val quality = if (release) DevicePolicyManager.PASSWORD_QUALITY_UNSPECIFIED else
            DpmPureParsers.passwordQuality(str(value, name)) ?: return Outcome.err("invalid_value", "unknown password quality")
        dpm.setPasswordQuality(admin, quality)
        return ok("password_quality" to dpm.getPasswordQuality(admin))
    }

    private fun applyPasswordExpiration(dpm: DevicePolicyManager, admin: ComponentName, value: Any?, release: Boolean, name: String): Outcome {
        val seconds = if (release) 0L else asUInt(value) ?: throw IllegalArgumentException("$name expects a non-negative integer")
        dpm.setPasswordExpirationTimeout(admin, seconds * 1000L)
        return ok("password_expiration_timeout_ms" to dpm.getPasswordExpirationTimeout(admin))
    }

    private fun applyUsbFileTransfer(dpm: DevicePolicyManager, admin: ComponentName, disabled: Boolean, role: String): Outcome {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            if (disabled && !dpm.canUsbDataSignalingBeDisabled()) return Outcome.err("unsupported_api", "USB data signaling cannot be disabled")
            if (role != ManagementRole.DEVICE_OWNER && role != ManagementRole.WORK_PROFILE) return Outcome.err("unsupported_scope", "requires device or profile owner")
            dpm.setUsbDataSignalingEnabled(!disabled)
            return ok("usb_file_transfer_disabled" to !dpm.isUsbDataSignalingEnabled())
        }
        applyRestriction(dpm, admin, UserManager.DISALLOW_USB_FILE_TRANSFER, disabled)
        return ok("usb_file_transfer_disabled" to restrictionActive(dpm, admin, UserManager.DISALLOW_USB_FILE_TRANSFER))
    }

    private fun applyWifiDisabled(dpm: DevicePolicyManager, admin: ComponentName, disabled: Boolean): Outcome {
        applyRestriction(dpm, admin, UserManager.DISALLOW_CHANGE_WIFI_STATE, disabled)
        val changed = try {
            dpm.setGlobalSetting(admin, Settings.Global.WIFI_ON, if (disabled) "0" else "1")
            true
        } catch (_: SecurityException) { false }
        if (disabled && !changed && !restrictionActive(dpm, admin, UserManager.DISALLOW_CHANGE_WIFI_STATE)) {
            return Outcome.err("unsupported_api", "Wi-Fi cannot be disabled on this device")
        }
        return ok(
            "wifi_disabled" to restrictionActive(dpm, admin, UserManager.DISALLOW_CHANGE_WIFI_STATE),
            "wifi_setting_changed" to changed,
        )
    }

    private fun applyRestriction(dpm: DevicePolicyManager, admin: ComponentName, key: String, enabled: Boolean) =
        if (enabled) dpm.addUserRestriction(admin, key) else dpm.clearUserRestriction(admin, key)

    private fun restrictionActive(dpm: DevicePolicyManager, admin: ComponentName, key: String): Boolean =
        try { dpm.getUserRestrictions(admin).getBoolean(key, false) } catch (_: Throwable) { false }

    private fun asStringList(value: Any?): List<String>? {
        val array = value as? JSONArray ?: return null
        return (0 until array.length()).map { array.opt(it) as? String ?: return null }
    }

    private fun asUInt(value: Any?): Long? {
        val number = value as? Number ?: return null
        val double = number.toDouble()
        if (double < 0 || double != Math.floor(double) || double > Long.MAX_VALUE.toDouble()) return null
        return number.toLong()
    }

    private fun parseJsonArray(raw: String?): JSONArray? =
        if (raw.isNullOrBlank()) null else try { JSONArray(raw) } catch (_: JSONException) { null }

    private fun parseStringArray(raw: String?): List<String> =
        parseJsonArray(raw)?.let { array -> (0 until array.length()).mapNotNull { array.opt(it) as? String } }
            ?: emptyList()

    private fun parseAppRestrictions(value: Any?): Map<String, Bundle>? {
        val obj = value as? JSONObject ?: return null
        val singlePackage = obj.optString("package", "")
        val single = obj.optJSONObject("restrictions")
        if (singlePackage.isNotBlank() && single != null) {
            return if (DpmPureParsers.validPackageName(singlePackage)) mapOf(singlePackage to bundleFromJson(single)) else null
        }
        val result = LinkedHashMap<String, Bundle>()
        val keys = obj.keys()
        while (keys.hasNext()) {
            val key = keys.next()
            val child = obj.opt(key)
            if (DpmPureParsers.validPackageName(key)) {
                if (child is JSONObject) result[key] = bundleFromJson(child) else return null
            } else {
                val split = DpmPureParsers.splitPackageKey(key) ?: return null
                putBundleValue(result.getOrPut(split.first) { Bundle() }, split.second, child)
            }
        }
        return result
    }

    private fun bundleFromJson(obj: JSONObject): Bundle = Bundle().also { bundle ->
        val keys = obj.keys()
        while (keys.hasNext()) keys.next().let { putBundleValue(bundle, it, obj.opt(it)) }
    }

    private fun putBundleValue(bundle: Bundle, key: String, value: Any?) {
        when (value) {
            null, JSONObject.NULL -> Unit
            is Boolean -> bundle.putBoolean(key, value)
            is Int -> bundle.putInt(key, value)
            is Long -> bundle.putLong(key, value)
            is Float -> bundle.putFloat(key, value)
            is Double -> bundle.putDouble(key, value)
            is Number -> bundle.putDouble(key, value.toDouble())
            is String -> bundle.putString(key, value)
            is JSONObject -> bundle.putBundle(key, bundleFromJson(value))
            is JSONArray -> {
                val items = (0 until value.length()).map { value.opt(it) }
                if (items.all { it is String }) {
                    bundle.putStringArrayList(key, items.mapTo(ArrayList()) { it as String })
                } else if (items.all { it is Number && it.toDouble() == Math.floor(it.toDouble()) }) {
                    bundle.putIntegerArrayList(key, items.mapTo(ArrayList()) { (it as Number).toInt() })
                } else {
                    bundle.putString(key, value.toString())
                }
            }
            else -> bundle.putString(key, value.toString())
        }
    }

    private fun launchablePackages(context: Context): List<String> =
        context.packageManager.queryIntentActivities(
            Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER), 0,
        ).map { it.activityInfo.packageName }.filter { it != context.packageName }.distinct().sorted()

    private fun packageInstalled(context: Context, packageName: String): Boolean =
        PlatformBridge.isPackageInstalled(context.packageManager, packageName)

    private fun parseFreezePeriods(value: Any?): List<FreezePeriod>? {
        val array = (value as? JSONArray) ?: (value as? JSONObject)?.let {
            it.optJSONArray("periods") ?: it.optJSONArray("freeze_periods") ?: it.optJSONArray("freezePeriods")
        } ?: return null
        val periods = ArrayList<FreezePeriod>(array.length())
        for (index in 0 until array.length()) {
            val item = array.optJSONObject(index) ?: return null
            val start = parseMonthDayValue(item.opt("start") ?: item.opt("start_month_day")) ?: return null
            val end = parseMonthDayValue(item.opt("end") ?: item.opt("end_month_day")) ?: return null
            periods.add(FreezePeriod(start, end))
        }
        return periods
    }

    private fun parseMonthDayValue(value: Any?): MonthDay? = when (value) {
        is String -> DpmPureParsers.parseMonthDay(value)
        is JSONObject -> {
            val month = value.optInt("month", 0)
            val day = value.optInt("day", 0)
            if (month in 1..12 && day in 1..31) {
                try { MonthDay.of(month, day) } catch (_: Exception) { null }
            } else null
        }
        else -> null
    }

    private fun currentInstallWindow(dpm: DevicePolicyManager): Pair<Int, Int>? {
        val current = dpm.getSystemUpdatePolicy()
        return if (current?.policyType == SystemUpdatePolicy.TYPE_INSTALL_WINDOWED)
            current.installWindowStart to current.installWindowEnd else null
    }

    private fun setUpdatePolicy(
        dpm: DevicePolicyManager, admin: ComponentName, window: Pair<Int, Int>?,
        freeze: List<FreezePeriod>, fallback: SystemUpdatePolicy,
    ): Outcome {
        val base = window?.let { SystemUpdatePolicy.createWindowedInstallPolicy(it.first, it.second) } ?: fallback
        val policy = if (freeze.isEmpty()) base else base.setFreezePeriods(freeze)
        dpm.setSystemUpdatePolicy(admin, policy)
        return describeUpdatePolicy(dpm)
    }

    private fun parseInstallWindow(value: Any?): Pair<Int, Int>? {
        val obj = value as? JSONObject ?: return null
        val start = parseWindowTime(obj.opt("start") ?: obj.opt("start_minutes") ?: obj.opt("startMinutes")) ?: return null
        val end = parseWindowTime(obj.opt("end") ?: obj.opt("end_minutes") ?: obj.opt("endMinutes")) ?: return null
        return if (start == end) null else start to end
    }

    private fun parseWindowTime(value: Any?): Int? = when (value) {
        is Number -> value.toInt().takeIf { it in 0..1439 }
        is String -> DpmPureParsers.parseTimeOfDay(value) ?: value.toIntOrNull()?.takeIf { it in 0..1439 }
        else -> null
    }

    private fun describeUpdatePolicy(dpm: DevicePolicyManager): Outcome {
        val policy = dpm.getSystemUpdatePolicy()
        return ok("policy_type" to policy?.policyType, "install_window_start" to policy?.installWindowStart,
            "install_window_end" to policy?.installWindowEnd, "freeze_periods" to policy?.freezePeriods?.size)
    }

    private data class WifiDefinition(val ssid: String, val security: String, val password: String?, val hidden: Boolean)

    private fun parseWifiNetworks(value: Any?): List<WifiDefinition>? {
        val array = (value as? JSONArray) ?: (value as? JSONObject)?.optJSONArray("networks") ?: return null
        val networks = ArrayList<WifiDefinition>(array.length())
        for (index in 0 until array.length()) {
            val item = array.optJSONObject(index) ?: return null
            val ssid = item.optString("ssid", "")
            val security = item.optString("security", "")
            if (ssid.isEmpty() || security.isEmpty()) return null
            val config = item.optJSONObject("config") ?: JSONObject()
            val password = firstString(config, "password", "passphrase", "psk", "preSharedKey")
                ?: firstString(item, "password", "passphrase")
            val hidden = config.optBoolean("hidden", config.optBoolean("hiddenSSID", false))
            networks.add(WifiDefinition(ssid, security, password, hidden))
        }
        return networks
    }

    private fun firstString(obj: JSONObject, vararg keys: String): String? =
        keys.firstNotNullOfOrNull { key -> obj.optString(key, "").takeIf { it.isNotEmpty() } }

    private fun applyWifiNetworks(context: Context, definitions: List<WifiDefinition>): Outcome {
        val wifiManager = context.getSystemService(WifiManager::class.java)
            ?: return Outcome.err("unsupported_api", "WifiManager unavailable")
        val suggestions = ArrayList<WifiNetworkSuggestion>()
        for (definition in definitions) {
            val normalized = DpmPureParsers.normalizeWifiSecurity(definition.security)
                ?: return Outcome.err("unsupported_setting", "unsupported Wi-Fi security")
            if (normalized == "wep") {
                return Outcome.err("unsupported_setting", "WEP Wi-Fi networks are not supported")
            }
            val builder = WifiNetworkSuggestion.Builder().setSsid(definition.ssid)
            if (definition.hidden) builder.setIsHiddenSsid(true)
            when (normalized) {
                "open" -> builder.setIsEnhancedOpen(false)
                "wpa2" -> builder.setWpa2Passphrase(
                    definition.password ?: return Outcome.err("invalid_value", "WPA2 network requires a password"),
                )
                "wpa3" -> builder.setWpa3Passphrase(
                    definition.password ?: return Outcome.err("invalid_value", "WPA3 network requires a password"),
                )
                "transition" -> {
                    val password = definition.password
                        ?: return Outcome.err("invalid_value", "WPA2/WPA3 network requires a password")
                    builder.setWpa2Passphrase(password)
                    builder.setWpa3Passphrase(password)
                }
            }
            suggestions.add(builder.build())
        }
        val existing = wifiManager.getNetworkSuggestions()
        if (existing.isNotEmpty() &&
            wifiManager.removeNetworkSuggestions(existing) != WifiManager.STATUS_NETWORK_SUGGESTIONS_SUCCESS
        ) {
            return Outcome.err("operation_failed", "could not remove existing Wi-Fi suggestions")
        }
        if (suggestions.isNotEmpty()) {
            val status = wifiManager.addNetworkSuggestions(suggestions)
            if (status != WifiManager.STATUS_NETWORK_SUGGESTIONS_SUCCESS) {
                return Outcome.err("operation_failed", "Wi-Fi suggestions were rejected (status " + status + ")")
            }
        }
        return ok("network_count" to suggestions.size)
    }

    private fun parseProxy(value: Any?): ProxyInfo? {
        val obj = value as? JSONObject ?: return null
        firstString(obj, "pac_url", "pacUrl")?.let { pac ->
            return try { ProxyInfo.buildPacProxy(Uri.parse(pac)) } catch (_: Exception) { null }
        }
        val host = firstString(obj, "host") ?: return null
        val port = obj.optInt("port", -1)
        if (port !in 1..65535) return null
        val exclusions = obj.optJSONArray("exclusions")
            ?: obj.optJSONArray("exclusion_list")
            ?: obj.optJSONArray("exclusionList")
        val list = exclusions?.let { array ->
            (0 until array.length()).mapNotNull { array.optString(it, "").takeIf { item -> item.isNotEmpty() } }
        } ?: emptyList()
        return try { ProxyInfo.buildDirectProxy(host, port, list) } catch (_: Exception) { null }
    }

    private fun decodeCertificate(text: String): ByteArray? {
        val trimmed = text.trim()
        if (trimmed.isEmpty()) return null
        return try {
            val body = if (trimmed.contains("BEGIN CERTIFICATE")) {
                trimmed.lineSequence().filter { !it.startsWith("-----") && it.isNotBlank() }.joinToString("")
            } else trimmed
            Base64.getDecoder().decode(body)
        } catch (_: IllegalArgumentException) { null }
    }

    private fun parseDelegatedGrants(value: Any?): Map<String, Set<String>>? {
        val array = (value as? JSONArray) ?: (value as? JSONObject)?.optJSONArray("grants") ?: return null
        val result = LinkedHashMap<String, MutableSet<String>>()
        for (index in 0 until array.length()) {
            val item = array.optJSONObject(index) ?: return null
            val pkg = item.optString("package", "")
            val scope = item.optString("scope", "")
            if (!DpmPureParsers.validPackageName(pkg) || scope.isBlank()) return null
            val dpmScope = DpmPureParsers.delegationScope(scope) ?: return null
            result.getOrPut(pkg) { LinkedHashSet() }.add(dpmScope)
        }
        return result
    }

    private fun parseDelegatedLedger(raw: String?): Map<String, List<String>> {
        if (raw.isNullOrBlank()) return emptyMap()
        val obj = try { JSONObject(raw) } catch (_: JSONException) { return emptyMap() }
        val result = LinkedHashMap<String, List<String>>()
        val keys = obj.keys()
        while (keys.hasNext()) {
            val key = keys.next()
            val array = obj.optJSONArray(key) ?: continue
            result[key] = (0 until array.length()).mapNotNull { array.optString(it, "").ifEmpty { null } }
        }
        return result
    }
}