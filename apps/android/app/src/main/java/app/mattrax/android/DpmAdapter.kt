// Legacy DPM password/cross-profile/encryption APIs remain required for API 30
// compatibility and preserve the registry's per-setting semantics.
@file:Suppress("DEPRECATION")
package app.mattrax.android
import android.app.ActivityOptions
import android.app.admin.*
import android.content.*
import android.content.pm.PackageManager
import android.net.ProxyInfo
import android.net.Uri
import android.net.wifi.*
import android.os.*
import android.provider.Settings
import org.json.*
import java.time.MonthDay
import java.util.Base64
/** Executes typed DPM commands from the Rust engine without policy evaluation in Kotlin. */
object DpmAdapter {
    private val DEVICE_OWNER_SETTINGS = setOf(
        "statusBarDisabled", "bluetoothDisabled", "connectivity.bluetoothDisabled", "wifiDisabled",
        "connectivity.wifiDisabled", "tetheringDisabled", "workProfile.crossProfileDataSharingDisabled",
        "updates.freezePeriods", "updates.installWindow", "kiosk.allowedPackages", "kiosk.lockTask",
        "vpn.alwaysOn", "delegatedGrants",
    )
    private val PROFILE_OWNER_SETTINGS = setOf(
        "workProfile.passwordQuality", "workProfile.passwordExpirationTimeout", "workProfile.maximumFailedPasswordsForWipe",
    )
    fun apply(commandJson: String): String = handle(commandJson, release = false)
    fun release(commandJson: String): String = handle(commandJson, release = true)

    fun reboot(): String = deviceAction { role, dpm, admin ->
        if (role != ManagementRole.DEVICE_OWNER) err("unsupported_scope", "reboot requires device owner")
        else { dpm.reboot(admin); ok() }
    }

    fun lock(): String = deviceAction { role, dpm, _ ->
        if (role == ManagementRole.NONE) err("unsupported_scope", "device has no device owner or profile owner role")
        else { dpm.lockNow(); ok() }
    }

    fun wipe(): String = deviceAction { role, dpm, _ ->
        when {
            role == ManagementRole.NONE -> err("unsupported_scope", "device has no device owner or profile owner role")
            role == ManagementRole.DEVICE_OWNER && Build.VERSION.SDK_INT >= 34 -> { dpm.wipeDevice(0); ok() }
            else -> { dpm.wipeData(0); ok() }
        }
    }

    private inline fun deviceAction(block: (String, DevicePolicyManager, ComponentName) -> String): String {
        return try {
            val context = AppContext.require()
            val role = ManagementRole.resolve(context)
            val dpm = context.getSystemService(DevicePolicyManager::class.java)
                ?: return err("unsupported_api", "DevicePolicyManager unavailable")
            val admin = ComponentName(context, MdmDeviceAdminReceiver::class.java)
            block(role, dpm, admin)
        } catch (e: SecurityException) { err("unsupported_scope", e.message ?: "permission denied by DevicePolicyManager") }
        catch (e: Throwable) { err("operation_failed", e.message ?: "DPM action failed") }
    }

    private fun handle(json: String, release: Boolean): String {
        val command = try { JSONObject(json) } catch (_: JSONException) {
            return err("invalid_request", "command is not valid JSON")
        }
        val context = AppContext.require()
        val setting = command.optString("setting", "")
        if (setting.isBlank()) return err("invalid_request", "missing setting")
        val scope = command.optString("scope", "")
        if (scope != "device" && scope != "profile") return err("invalid_request", "scope must be device or profile")
        val role = ManagementRole.resolve(context)
        if (role == ManagementRole.NONE) return err("unsupported_scope", "device has no device owner or profile owner role")
        if (role == ManagementRole.WORK_PROFILE && scope == "device") return err("unsupported_scope", "device scope requires device owner")
        if (!release && (!command.has("value") || command.isNull("value"))) return err("invalid_request", "missing value")
        val value = if (release) JSONObject.NULL else command.opt("value")
        val previous = if (command.has("effect") && !command.isNull("effect")) command.get("effect").toString() else null
        val slot = EffectSlot(previous)
        return try { execute(context, setting, scope, value, release, role, slot).withEffect(slot) }
        catch (e: SecurityException) { err("unsupported_scope", e.message ?: "permission denied by DevicePolicyManager") }
        catch (_: PackageManager.NameNotFoundException) { err("invalid_value", "package not found") }
        catch (e: IllegalArgumentException) { err("invalid_value", e.message ?: "invalid value") }
        catch (e: JSONException) { err("invalid_value", e.message ?: "invalid JSON value") }
        catch (e: Throwable) { err("operation_failed", e.message ?: "DPM operation failed") }
    }
    private fun execute(context: Context, setting: String, scope: String, value: Any?, release: Boolean, role: String, ledger: EffectSlot): String {
        val dpm = context.getSystemService(DevicePolicyManager::class.java)
            ?: return err("unsupported_api", "DevicePolicyManager unavailable")
        val admin = ComponentName(context, MdmDeviceAdminReceiver::class.java)
        val key = "$scope:$setting"
        if ((setting in DEVICE_OWNER_SETTINGS && role != ManagementRole.DEVICE_OWNER) ||
            (setting in PROFILE_OWNER_SETTINGS && role != ManagementRole.WORK_PROFILE)) {
            val message = if (setting in DEVICE_OWNER_SETTINGS) "setting requires device owner" else "setting requires profile owner"
            return err("unsupported_scope", message)
        }
        when (setting) {
            "cameraDisabled" -> {
                val d = !release && bool(value, "cameraDisabled"); dpm.setCameraDisabled(admin, d)
                return ok("camera_disabled" to try { dpm.getCameraDisabled(admin) } catch (_: Throwable) { d })
            }
            "statusBarDisabled" -> {
                val d = !release && bool(value, "statusBarDisabled")
                if (!dpm.setStatusBarDisabled(admin, d)) return err("operation_failed", "status bar could not be changed")
                return ok("status_bar_disabled" to d)
            }
            "usbFileTransferDisabled", "connectivity.usbFileTransferDisabled" ->
                return applyUsbFileTransfer(dpm, admin, !release && bool(value, "usbFileTransferDisabled"))
            "bluetoothDisabled", "connectivity.bluetoothDisabled" -> return ok("bluetooth_disabled" to
                setRestriction(dpm, admin, UserManager.DISALLOW_BLUETOOTH, !release && bool(value, "bluetoothDisabled")))
            "wifiDisabled", "connectivity.wifiDisabled" ->
                return applyWifiDisabled(dpm, admin, !release && bool(value, "wifiDisabled"))
            "tetheringDisabled" -> {
                val d = !release && bool(value, "tetheringDisabled")
                applyRestriction(dpm, admin, UserManager.DISALLOW_CONFIG_TETHERING, d)
                if (Build.VERSION.SDK_INT >= 33) applyRestriction(dpm, admin, "no_wifi_tethering", d)
                return ok("tethering_disabled" to restrictionActive(dpm, admin, UserManager.DISALLOW_CONFIG_TETHERING))
            }
            "keyguardDisabledFeatures" -> {
                val flags = if (release) 0 else DpmPureParsers.keyguardFeatureMask(strList(value, "keyguardDisabledFeatures"))
                    ?: return err("invalid_value", "unknown keyguard feature")
                dpm.setKeyguardDisabledFeatures(admin, flags)
                return ok("keyguard_disabled_features" to dpm.getKeyguardDisabledFeatures(admin))
            }
            "biometrics.disabled" -> {
                val mask = DpmPureParsers.keyguardBiometricMask()
                val current = dpm.getKeyguardDisabledFeatures(admin)
                val next = if (!release && bool(value, "biometrics.disabled")) current or mask else current and mask.inv()
                dpm.setKeyguardDisabledFeatures(admin, next)
                return ok("biometrics_disabled" to ((dpm.getKeyguardDisabledFeatures(admin) and mask) != 0))
            }
            "passwords.quality", "workProfile.passwordQuality" -> {
                val quality = if (release) DevicePolicyManager.PASSWORD_QUALITY_UNSPECIFIED
                else DpmPureParsers.passwordQuality(str(value, setting)) ?: return err("invalid_value", "unknown password quality")
                dpm.setPasswordQuality(admin, quality)
                return ok("password_quality" to dpm.getPasswordQuality(admin))
            }
            "passwords.minimumLength" -> return intPolicy(
                if (release) 0 else intValue(value, setting), "password_minimum_length",
                { dpm.setPasswordMinimumLength(admin, it) }, { dpm.getPasswordMinimumLength(admin) },
            )
            "passwords.expirationTimeout", "workProfile.passwordExpirationTimeout" -> {
                val seconds = if (release) 0L else asUInt(value)
                    ?: throw IllegalArgumentException("$setting expects a non-negative integer")
                dpm.setPasswordExpirationTimeout(admin, seconds * 1000L)
                return ok("password_expiration_timeout_ms" to dpm.getPasswordExpirationTimeout(admin))
            }
            "passwords.historyLength" -> return intPolicy(
                if (release) 0 else intValue(value, setting), "password_history_length",
                { dpm.setPasswordHistoryLength(admin, it) }, { dpm.getPasswordHistoryLength(admin) },
            )
            "passwords.maxFailedAttempts",
            "workProfile.maximumFailedPasswordsForWipe" -> return intPolicy(
                if (release) 0 else intValue(value, setting), "maximum_failed_passwords_for_wipe",
                { dpm.setMaximumFailedPasswordsForWipe(admin, it) }, { dpm.getMaximumFailedPasswordsForWipe(admin) },
            )
            "workProfile.crossProfileDataSharingDisabled" -> {
                val d = !release && bool(value, "workProfile.crossProfileDataSharingDisabled")
                applyRestriction(dpm, admin, UserManager.DISALLOW_CROSS_PROFILE_COPY_PASTE, d)
                applyRestriction(dpm, admin, UserManager.DISALLOW_SHARE_INTO_MANAGED_PROFILE, d)
                dpm.setCrossProfileCallerIdDisabled(admin, d); dpm.setCrossProfileContactsSearchDisabled(admin, d)
                dpm.setBluetoothContactSharingDisabled(admin, d)
                return ok("cross_profile_data_sharing_disabled" to d)
            }
            "encryptionPolicy" -> {
                if (release) return err("unsupported_setting", "encryptionPolicy cannot be released")
                val policy = str(value, "encryptionPolicy")
                if (policy != "ENABLED" && policy != "REQUIRED") return err("invalid_value", "unknown encryption policy")
                val status = dpm.setStorageEncryption(admin, true)
                if (status == DevicePolicyManager.ENCRYPTION_STATUS_UNSUPPORTED) {
                    return err("unsupported_api", "storage encryption is not supported")
                }
                return ok("storage_encryption_status" to status)
            }
            "apps.unknownSourcesDisabled" -> return ok("unknown_sources_disabled" to
                setRestriction(dpm, admin, UserManager.DISALLOW_INSTALL_UNKNOWN_SOURCES, !release && bool(value, "apps.unknownSourcesDisabled")))
            "appRestrictions" -> {
                val desired = if (release) emptyMap() else parseAppRestrictions(value)
                    ?: return err("invalid_value", "appRestrictions expects an object keyed by package")
                val previous = parseStringArray(ledger.get(key)).toSet(); val packages = desired.keys
                for (pkg in previous - packages) dpm.setApplicationRestrictions(admin, pkg, Bundle())
                for ((pkg, bundle) in desired) dpm.setApplicationRestrictions(admin, pkg, bundle)
                ledger.set(key, if (release) null else JSONArray(packages.toList()).toString())
                return ok("packages" to packages.sorted())
            }
            "allowedApps" -> {
                val allow = if (release) null else strList(value, setting)
                if (allow != null && allow.any { !DpmPureParsers.validPackageName(it) }) {
                    return err("invalid_value", "allowedApps contains an invalid package name")
                }
                val packages = launchablePackages(context); val previous = parseStringArray(ledger.get(key))
                val suspended = if (allow == null) emptyList() else packages.filter { it !in allow.toSet() }.sorted()
                unsuspendInstalled(context, dpm, admin, previous.toSet() - suspended.toSet())
                if (!suspendPackages(dpm, admin, suspended)) return err("operation_failed", "some packages could not be suspended")
                ledger.set(key, if (allow == null) null else JSONArray(suspended).toString())
                return ok("suspended" to suspended)
            }
            "blockedApps" -> {
                val desired = if (release) emptyList() else strList(value, setting)
                if (desired.any { !DpmPureParsers.validPackageName(it) }) {
                    return err("invalid_value", "blockedApps contains an invalid package name")
                }
                val previous = parseStringArray(ledger.get(key))
                val installed = desired.filter { packageInstalled(context, it) }.distinct()
                unsuspendInstalled(context, dpm, admin, previous.toSet() - installed.toSet())
                if (!suspendPackages(dpm, admin, installed)) return err("operation_failed", "some packages could not be suspended")
                ledger.set(key, if (release) null else JSONArray(installed).toString())
                return ok("blocked" to installed)
            }
            "permissions.deny", "permissions.grant" -> {
                val entries = if (release) emptyList() else strList(value, setting)
                val previous = parseStringArray(ledger.get(key))
                for (entry in previous.filter { it !in entries.toSet() }) {
                    val (pkg, permission) = permissionEntry(entry)
                    dpm.setPermissionGrantState(admin, pkg, permission, DevicePolicyManager.PERMISSION_GRANT_STATE_DEFAULT)
                }
                val state = if (setting == "permissions.grant") DevicePolicyManager.PERMISSION_GRANT_STATE_GRANTED
                else DevicePolicyManager.PERMISSION_GRANT_STATE_DENIED
                for (entry in entries) {
                    val (pkg, permission) = permissionEntry(entry)
                    if (!dpm.setPermissionGrantState(admin, pkg, permission, state)) {
                        return err("operation_failed", "permission grant state was rejected")
                    }
                }
                ledger.set(key, if (release || entries.isEmpty()) null else JSONArray(entries).toString())
                return ok("entries" to entries)
            }
            "updates.freezePeriods" -> {
                val window = currentInstallWindow(dpm)
                if (release) return setUpdatePolicy(dpm, admin, window, emptyList(), SystemUpdatePolicy.createAutomaticInstallPolicy())
                val periods = parseFreezePeriods(value) ?: return err("invalid_value", "updates.freezePeriods expects freeze periods")
                return setUpdatePolicy(dpm, admin, window, periods, SystemUpdatePolicy.createPostponeInstallPolicy())
            }
            "updates.installWindow" -> {
                val window = if (release) null
                else parseInstallWindow(value) ?: return err("invalid_value", "updates.installWindow expects start and end times")
                val freeze = dpm.getSystemUpdatePolicy()?.freezePeriods ?: emptyList()
                val fallback = if (freeze.isEmpty()) SystemUpdatePolicy.createAutomaticInstallPolicy()
                else SystemUpdatePolicy.createPostponeInstallPolicy()
                return setUpdatePolicy(dpm, admin, window, freeze, fallback)
            }
            "kiosk.allowedPackages" -> {
                val packages = if (release) emptyList() else strList(value, setting)
                if (packages.any { !DpmPureParsers.validPackageName(it) }) {
                    return err("invalid_value", "kiosk.allowedPackages contains an invalid package name")
                }
                val clean = packages.distinct().sorted(); dpm.setLockTaskPackages(admin, clean.toTypedArray())
                return ok("lock_task_packages" to clean)
            }
            "kiosk.lockTask" -> {
                val enabled = !release && bool(value, "kiosk.lockTask")
                return if (enabled) startLockTask(context, dpm, admin) else stopLockTask(dpm, admin)
            }
            "wifi.networks" -> {
                val networks = if (release) emptyList() else parseWifiNetworks(value)
                    ?: return err("invalid_value", "wifi.networks expects network definitions")
                return applyWifiNetworks(context, networks)
            }
            "vpn.alwaysOn" -> {
                if (release) { dpm.setAlwaysOnVpnPackage(admin, null, false); return ok("vpn_package" to null) }
                val config = value as? JSONObject ?: return err("invalid_value", "vpn.alwaysOn expects an object")
                val pkg = config.optString("package", "").ifBlank { config.optString("package_name", "") }
                if (pkg.isBlank()) { dpm.setAlwaysOnVpnPackage(admin, null, false); return ok("vpn_package" to null) }
                if (!DpmPureParsers.validPackageName(pkg)) return err("invalid_value", "invalid VPN package name")
                val lockdown = config.optBoolean("lockdown", false)
                val allowlist = config.optJSONArray("allowed_packages") ?: config.optJSONArray("allowedApps")
                if (allowlist != null) {
                    val packages = (0 until allowlist.length()).mapNotNull {
                        allowlist.optString(it, "").takeIf { item -> item.isNotBlank() }
                    }.toCollection(LinkedHashSet())
                    dpm.setAlwaysOnVpnPackage(admin, pkg, lockdown, packages)
                } else dpm.setAlwaysOnVpnPackage(admin, pkg, lockdown)
                return ok("vpn_package" to dpm.getAlwaysOnVpnPackage(admin), "lockdown" to dpm.isAlwaysOnVpnLockdownEnabled(admin))
            }
            "proxy.global" -> {
                if (release) { dpm.setRecommendedGlobalProxy(admin, null); return ok("proxy" to null) }
                val proxy = parseProxy(value) ?: return err("invalid_value", "proxy.global expects host and port or pac_url")
                dpm.setRecommendedGlobalProxy(admin, proxy)
                return ok("proxy_set" to true)
            }
            "certificates.caCertificates" -> {
                val certs = if (release) emptyList() else strList(value, setting)
                val decoded = certs.map { decodeCertificate(it) ?: return err("invalid_value", "invalid CA certificate") }
                val previous = parseStringArray(ledger.get(key)).toSet()
                for (old in previous - certs.toSet()) {
                    val bytes = decodeCertificate(old) ?: continue
                    if (dpm.hasCaCertInstalled(admin, bytes)) dpm.uninstallCaCert(admin, bytes)
                }
                for ((index, cert) in certs.withIndex()) {
                    val bytes = decoded[index]
                    if (!dpm.hasCaCertInstalled(admin, bytes) && !dpm.installCaCert(admin, bytes)) {
                        return err("operation_failed", "CA certificate was rejected")
                    }
                }
                ledger.set(key, if (release) null else JSONArray(certs).toString())
                return ok("installed" to certs.size)
            }
            "delegatedGrants" -> {
                val grants = if (release) emptyMap() else parseDelegatedGrants(value)
                    ?: return err("invalid_value", "delegatedGrants expects (package, scope) grants")
                val previous = parseDelegatedLedger(ledger.get(key))
                for (pkg in previous.keys - grants.keys) dpm.setDelegatedScopes(admin, pkg, emptyList())
                for ((pkg, scopes) in grants) dpm.setDelegatedScopes(admin, pkg, scopes.sorted())
                ledger.set(key, if (release) null else JSONObject(grants.mapValues { it.value.toList() }).toString())
                return ok("grants" to grants.mapValues { it.value.sorted() })
            }
            "management.maximumSyncIntervalMinutes" -> {
                val minutes = if (release) 60L else asUInt(value)
                    ?: return err("invalid_value", "management.maximumSyncIntervalMinutes expects an integer")
                if (minutes < 1) return err("invalid_value", "interval must be positive")
                ScheduleAdapter.schedulePeriodicSync(context, minutes)
                return ok("maximum_sync_interval_minutes" to minutes)
            }
            "management.requireStrongBox" -> {
                val required = !release && bool(value, "management.requireStrongBox")
                if (required && !PlatformBridge.hasStrongBox(context.packageManager)) {
                    return err("unsupported_api", "StrongBox is not available on this device")
                }
                return ok("require_strongbox" to required)
            }
            "management.playIntegrityEnabled" -> {
                val enabled = !release && bool(value, "management.playIntegrityEnabled")
                if (enabled) {
                    if (!PlatformBridge.isPackageInstalled(context.packageManager, "com.google.android.gms")) {
                        return err("play_services_missing", "Google Play Services is not installed")
                    }
                    return err("unsupported_api", "Play Integrity integration is not enabled")
                }
                return ok("play_integrity_enabled" to false)
            }
            else -> return err("unsupported_setting", "unknown setting")
        }
    }
    private fun ok(vararg v: Pair<String, Any?>) = JSONObject().put("ok", true)
        .put("observed", JSONObject.wrap(mapOf(*v)) ?: JSONObject.NULL).toString()
    private fun err(code: String, message: String) = JSONObject().put("ok", false)
        .put("code", code).put("message", message).toString()
    private fun bool(value: Any?, name: String) = value as? Boolean ?: throw IllegalArgumentException("$name expects a boolean")
    private fun str(value: Any?, name: String) = value as? String ?: throw IllegalArgumentException("$name expects a string")
    private fun strList(value: Any?, name: String) = asStringList(value) ?: throw IllegalArgumentException("$name expects a string array")
    private fun intValue(value: Any?, name: String) = (asUInt(value)
        ?: throw IllegalArgumentException("$name expects a non-negative integer")).coerceAtMost(Int.MAX_VALUE.toLong()).toInt()
    private fun intPolicy(value: Int, key: String, set: (Int) -> Unit, get: () -> Int) = run { set(value); ok(key to get()) }
    private fun startLockTask(context: Context, dpm: DevicePolicyManager, admin: ComponentName): String {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.P) return err("unsupported_api", "kiosk mode requires Android 9")
        val pkg = dpm.getLockTaskPackages(admin).firstOrNull()
            ?: return err("invalid_value", "kiosk.lockTask needs kiosk.allowedPackages")
        val intent = context.packageManager.getLaunchIntentForPackage(pkg)
            ?: return err("invalid_value", "kiosk app $pkg is not installed or has no launcher activity")
        dpm.setLockTaskFeatures(admin, DevicePolicyManager.LOCK_TASK_FEATURE_NONE)
        intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
        val options = ActivityOptions.makeBasic().setLockTaskEnabled(true)
        context.startActivity(intent, options.toBundle())
        return ok("lock_task" to true, "lock_task_package" to pkg)
    }
    private fun stopLockTask(dpm: DevicePolicyManager, admin: ComponentName): String {
        val packages = dpm.getLockTaskPackages(admin)
        dpm.setLockTaskPackages(admin, emptyArray())
        dpm.setLockTaskPackages(admin, packages)
        return ok("lock_task" to false)
    }
    private fun permissionEntry(entry: String) = DpmPureParsers.splitPackagePermission(entry)
        ?: throw IllegalArgumentException("invalid package.permission entry")
    private fun applyUsbFileTransfer(dpm: DevicePolicyManager, admin: ComponentName, disabled: Boolean): String {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            if (disabled && !dpm.canUsbDataSignalingBeDisabled()) return err("unsupported_api", "USB data signaling cannot be disabled")
            dpm.setUsbDataSignalingEnabled(!disabled)
            return ok("usb_file_transfer_disabled" to !dpm.isUsbDataSignalingEnabled())
        }
        return ok("usb_file_transfer_disabled" to setRestriction(dpm, admin, UserManager.DISALLOW_USB_FILE_TRANSFER, disabled))
    }
    private fun applyWifiDisabled(dpm: DevicePolicyManager, admin: ComponentName, disabled: Boolean): String {
        applyRestriction(dpm, admin, UserManager.DISALLOW_CHANGE_WIFI_STATE, disabled)
        val changed = try {
            dpm.setGlobalSetting(admin, Settings.Global.WIFI_ON, if (disabled) "0" else "1"); true
        } catch (_: SecurityException) { false }
        val active = restrictionActive(dpm, admin, UserManager.DISALLOW_CHANGE_WIFI_STATE)
        if (disabled && !changed && !active) return err("unsupported_api", "Wi-Fi cannot be disabled on this device")
        return ok("wifi_disabled" to active, "wifi_setting_changed" to changed)
    }
    private fun applyRestriction(dpm: DevicePolicyManager, admin: ComponentName, key: String, enabled: Boolean) =
        if (enabled) dpm.addUserRestriction(admin, key) else dpm.clearUserRestriction(admin, key)
    private fun setRestriction(dpm: DevicePolicyManager, admin: ComponentName, key: String, enabled: Boolean) =
        applyRestriction(dpm, admin, key, enabled).let { restrictionActive(dpm, admin, key) }
    private fun restrictionActive(dpm: DevicePolicyManager, admin: ComponentName, key: String): Boolean =
        try { dpm.getUserRestrictions(admin).getBoolean(key, false) } catch (_: Throwable) { false }
    private fun asStringList(value: Any?): List<String>? {
        val array = value as? JSONArray ?: return null
        return (0 until array.length()).map { array.opt(it) as? String ?: return null }
    }
    private fun asUInt(value: Any?): Long? {
        val number = value as? Number ?: return null
        val double = number.toDouble()
        return if (double < 0 || double != Math.floor(double) || double > Long.MAX_VALUE.toDouble()) null else number.toLong()
    }
    private fun parseStringArray(raw: String?): List<String> = raw?.takeIf { it.isNotBlank() }
        ?.let { try { JSONArray(it) } catch (_: JSONException) { null } }
        ?.let { array -> (0 until array.length()).mapNotNull { array.opt(it) as? String } } ?: emptyList()
    private fun parseAppRestrictions(value: Any?): Map<String, Bundle>? {
        val obj = value as? JSONObject ?: return null
        val singlePackage = obj.optString("package", "")
        val single = obj.optJSONObject("restrictions")
        if (singlePackage.isNotBlank() && single != null) {
            return if (DpmPureParsers.validPackageName(singlePackage)) mapOf(singlePackage to bundleFromJson(single)) else null
        }
        val result = LinkedHashMap<String, Bundle>()
        for (k in obj.keys().asSequence()) {
            val child = obj.opt(k)
            if (DpmPureParsers.validPackageName(k)) {
                if (child is JSONObject) result[k] = bundleFromJson(child) else return null
            } else {
                val split = DpmPureParsers.splitPackageKey(k) ?: return null
                putBundleValue(result.getOrPut(split.first) { Bundle() }, split.second, child)
            }
        }
        return result
    }
    private fun bundleFromJson(obj: JSONObject) = Bundle().also { b ->
        for (k in obj.keys().asSequence()) putBundleValue(b, k, obj.opt(k))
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
            is JSONArray -> putArrayValue(bundle, key, value)
            else -> bundle.putString(key, value.toString())
        }
    }
    private fun putArrayValue(bundle: Bundle, key: String, array: JSONArray) {
        val items = (0 until array.length()).map { array.opt(it) }
        when {
            items.all { it is String } -> bundle.putStringArrayList(key, items.mapTo(ArrayList()) { it as String })
            items.all { it is Number && it.toDouble() == Math.floor(it.toDouble()) } ->
                bundle.putIntegerArrayList(key, items.mapTo(ArrayList()) { (it as Number).toInt() })
            else -> bundle.putString(key, array.toString())
        }
    }
    private fun launchablePackages(context: Context): List<String> =
        context.packageManager.queryIntentActivities(Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER), 0)
            .map { it.activityInfo.packageName }.filter { it != context.packageName }.distinct().sorted()
    private fun packageInstalled(context: Context, packageName: String): Boolean =
        PlatformBridge.isPackageInstalled(context.packageManager, packageName)
    private fun unsuspendInstalled(context: Context, dpm: DevicePolicyManager, admin: ComponentName, packages: Collection<String>) {
        val installed = packages.filter { packageInstalled(context, it) }
        if (installed.isNotEmpty()) dpm.setPackagesSuspended(admin, installed.toTypedArray(), false)
    }
    private fun suspendPackages(dpm: DevicePolicyManager, admin: ComponentName, packages: List<String>): Boolean =
        packages.isEmpty() || dpm.setPackagesSuspended(admin, packages.toTypedArray(), true).isEmpty()
    private fun parseFreezePeriods(value: Any?): List<FreezePeriod>? {
        val array = (value as? JSONArray) ?: (value as? JSONObject)?.let {
            it.optJSONArray("periods") ?: it.optJSONArray("freeze_periods") ?: it.optJSONArray("freezePeriods")
        } ?: return null
        return (0 until array.length()).map { index ->
            val item = array.optJSONObject(index) ?: return null
            val start = parseMonthDayValue(item.opt("start") ?: item.opt("start_month_day")) ?: return null
            val end = parseMonthDayValue(item.opt("end") ?: item.opt("end_month_day")) ?: return null
            FreezePeriod(start, end)
        }
    }
    private fun parseMonthDayValue(value: Any?): MonthDay? = when (value) {
        is String -> DpmPureParsers.parseMonthDay(value)
        is JSONObject -> {
            val month = value.optInt("month", 0); val day = value.optInt("day", 0)
            if (month in 1..12 && day in 1..31) try { MonthDay.of(month, day) } catch (_: Exception) { null } else null
        }
        else -> null
    }
    private fun currentInstallWindow(dpm: DevicePolicyManager): Pair<Int, Int>? =
        dpm.getSystemUpdatePolicy()?.takeIf { it.policyType == SystemUpdatePolicy.TYPE_INSTALL_WINDOWED }
            ?.let { it.installWindowStart to it.installWindowEnd }
    private fun setUpdatePolicy(
        dpm: DevicePolicyManager, admin: ComponentName, window: Pair<Int, Int>?,
        freeze: List<FreezePeriod>, fallback: SystemUpdatePolicy,
    ): String {
        val base = window?.let { SystemUpdatePolicy.createWindowedInstallPolicy(it.first, it.second) } ?: fallback
        dpm.setSystemUpdatePolicy(admin, if (freeze.isEmpty()) base else base.setFreezePeriods(freeze))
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
    private fun describeUpdatePolicy(dpm: DevicePolicyManager): String {
        val p = dpm.getSystemUpdatePolicy()
        return ok("policy_type" to p?.policyType, "install_window_start" to p?.installWindowStart,
            "install_window_end" to p?.installWindowEnd, "freeze_periods" to p?.freezePeriods?.size)
    }
    private data class WifiDefinition(val ssid: String, val security: String, val password: String?, val hidden: Boolean)
    private fun parseWifiNetworks(value: Any?): List<WifiDefinition>? {
        val array = (value as? JSONArray) ?: (value as? JSONObject)?.optJSONArray("networks") ?: return null
        return (0 until array.length()).map { index ->
            val item = array.optJSONObject(index) ?: return null
            val ssid = item.optString("ssid", ""); val security = item.optString("security", "")
            if (ssid.isEmpty() || security.isEmpty()) return null
            val config = item.optJSONObject("config") ?: JSONObject()
            val password = firstString(config, "password", "passphrase", "psk", "preSharedKey")
                ?: firstString(item, "password", "passphrase")
            WifiDefinition(ssid, security, password, config.optBoolean("hidden", config.optBoolean("hiddenSSID", false)))
        }
    }
    private fun applyWifiNetworks(context: Context, definitions: List<WifiDefinition>): String {
        val wifiManager = context.getSystemService(WifiManager::class.java) ?: return err("unsupported_api", "WifiManager unavailable")
        val suggestions = definitions.map { definition ->
            val normalized = DpmPureParsers.normalizeWifiSecurity(definition.security)
                ?: return err("unsupported_setting", "unsupported Wi-Fi security")
            if (normalized == "wep") return err("unsupported_setting", "WEP Wi-Fi networks are not supported")
            val builder = WifiNetworkSuggestion.Builder().setSsid(definition.ssid)
            if (definition.hidden) builder.setIsHiddenSsid(true)
            when (normalized) {
                "open" -> builder.setIsEnhancedOpen(false)
                "wpa2" -> builder.setWpa2Passphrase(definition.password ?: return err("invalid_value", "WPA2 network requires a password"))
                "wpa3" -> builder.setWpa3Passphrase(definition.password ?: return err("invalid_value", "WPA3 network requires a password"))
                "transition" -> {
                    val password = definition.password ?: return err("invalid_value", "WPA2/WPA3 network requires a password")
                    builder.setWpa2Passphrase(password); builder.setWpa3Passphrase(password)
                }
            }
            builder.build()
        }
        val existing = wifiManager.getNetworkSuggestions()
        if (existing.isNotEmpty() && wifiManager.removeNetworkSuggestions(existing) != WifiManager.STATUS_NETWORK_SUGGESTIONS_SUCCESS) {
            return err("operation_failed", "could not remove existing Wi-Fi suggestions")
        }
        if (suggestions.isNotEmpty()) {
            val status = wifiManager.addNetworkSuggestions(suggestions)
            if (status != WifiManager.STATUS_NETWORK_SUGGESTIONS_SUCCESS) {
                return err("operation_failed", "Wi-Fi suggestions were rejected (status " + status + ")")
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
        val exclusions = obj.optJSONArray("exclusions") ?: obj.optJSONArray("exclusion_list") ?: obj.optJSONArray("exclusionList")
        val list = exclusions?.let { array ->
            (0 until array.length()).mapNotNull { array.optString(it, "").takeIf { item -> item.isNotEmpty() } }
        } ?: emptyList()
        return try { ProxyInfo.buildDirectProxy(host, port, list) } catch (_: Exception) { null }
    }
    private fun decodeCertificate(text: String): ByteArray? {
        val trimmed = text.trim()
        if (trimmed.isEmpty()) return null
        return try {
            val body = if (trimmed.contains("BEGIN CERTIFICATE"))
                trimmed.lineSequence().filter { !it.startsWith("-----") && it.isNotBlank() }.joinToString("")
            else trimmed
            Base64.getDecoder().decode(body)
        } catch (_: IllegalArgumentException) { null }
    }
    private fun parseDelegatedGrants(value: Any?): Map<String, Set<String>>? {
        val array = (value as? JSONArray) ?: (value as? JSONObject)?.optJSONArray("grants") ?: return null
        val result = LinkedHashMap<String, MutableSet<String>>()
        for (index in 0 until array.length()) {
            val item = array.optJSONObject(index) ?: return null
            val pkg = item.optString("package", ""); val scope = item.optString("scope", "")
            if (!DpmPureParsers.validPackageName(pkg) || scope.isBlank()) return null
            val dpmScope = DpmPureParsers.delegationScope(scope) ?: return null
            result.getOrPut(pkg) { LinkedHashSet() }.add(dpmScope)
        }
        return result
    }
    private fun parseDelegatedLedger(raw: String?): Map<String, List<String>> {
        if (raw.isNullOrBlank()) return emptyMap()
        val obj = try { JSONObject(raw) } catch (_: JSONException) { return emptyMap() }
        return obj.keys().asSequence().mapNotNull { key ->
            val array = obj.optJSONArray(key) ?: return@mapNotNull null
            key to (0 until array.length()).mapNotNull { array.optString(it, "").ifEmpty { null } }
        }.toMap(LinkedHashMap())
    }
}

/**
 * The record of what an earlier apply of one setting changed, as the engine
 * stores it. [get] is that record, and [set] is what this call changed. The
 * engine keeps it in its ledger and passes it back on the next apply or release.
 */
private class EffectSlot(private val previous: String?) {
    var current: String? = previous
        private set

    fun get(key: String): String? = previous

    fun set(key: String, value: String?) {
        current = value
    }
}

private fun String.withEffect(slot: EffectSlot): String {
    val json = JSONObject(this)
    json.put("effect", slot.current?.let { JSONTokener(it).nextValue() } ?: JSONObject.NULL)
    return json.toString()
}
