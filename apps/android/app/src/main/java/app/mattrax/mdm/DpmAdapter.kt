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
 * Executes typed DPM commands from the Rust engine. This adapter knows how to
 * translate a registry setting into DevicePolicyManager calls, checks the
 * actual device-owner/profile-owner role and returns stable error codes. It
 * contains no policy merge or evaluation logic.
 */
object DpmAdapter {
    private class Outcome(
        val ok: Boolean,
        val observed: Any? = null,
        val code: String? = null,
        val message: String? = null,
    ) {
        fun toJson(): String {
            val json = JSONObject().put("ok", ok)
            if (ok) {
                val wrapped = if (observed == null) JSONObject.NULL else JSONObject.wrap(observed) ?: JSONObject.NULL
                json.put("observed", wrapped)
            } else {
                json.put("code", code ?: "operation_failed")
                json.put("message", message ?: "operation failed")
            }
            return json.toString()
        }

        companion object {
            fun ok(observed: Any? = null): Outcome = Outcome(true, observed)
            fun err(code: String, message: String): Outcome = Outcome(false, null, code, message)
        }
    }

    fun apply(commandJson: String): String = handle(commandJson, release = false)

    fun release(commandJson: String): String = handle(commandJson, release = true)

    // These legacy DevicePolicyManager APIs are deprecated on newer Android
    // releases but remain the only API on supported API 30 devices and preserve
    // the registry's per-setting password/cross-profile semantics.
    @Suppress("DEPRECATION")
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

        val hasRestore = release && command.has("restore") && !command.isNull("restore")
        val restoreValue = if (hasRestore) command.opt("restore") else null
        val value: Any?
        val effectiveRelease: Boolean
        if (release) {
            if (hasRestore) {
                value = restoreValue
                effectiveRelease = false
            } else {
                value = JSONObject.NULL
                effectiveRelease = true
            }
        } else {
            if (!command.has("value") || command.isNull("value")) {
                return Outcome.err("invalid_request", "missing value").toJson()
            }
            value = command.opt("value")
            effectiveRelease = false
        }

        val outcome = try {
            execute(context, setting, scope, value, effectiveRelease, role)
        } catch (error: SecurityException) {
            Outcome.err("unsupported_scope", error.message ?: "permission denied by DevicePolicyManager")
        } catch (error: PackageManager.NameNotFoundException) {
            Outcome.err("invalid_value", "package not found")
        } catch (error: IllegalArgumentException) {
            Outcome.err("invalid_value", error.message ?: "invalid value")
        } catch (error: JSONException) {
            Outcome.err("invalid_value", error.message ?: "invalid JSON value")
        } catch (error: Throwable) {
            Outcome.err("operation_failed", error.message ?: "DPM operation failed")
        }
        return outcome.toJson()
    }

    private fun execute(
        context: Context,
        setting: String,
        scope: String,
        value: Any?,
        release: Boolean,
        role: String,
    ): Outcome {
        val dpm = context.getSystemService(DevicePolicyManager::class.java)
            ?: return Outcome.err("unsupported_api", "DevicePolicyManager unavailable")
        val admin = ComponentName(context, MdmDeviceAdminReceiver::class.java)
        val ledger = EffectLedger(context)
        val ledgerKey = EffectLedger.key(scope, setting)

        when (setting) {
            "cameraDisabled" -> {
                val disabled = if (release) false else asBool(value)
                    ?: return Outcome.err("invalid_value", "cameraDisabled expects a boolean")
                dpm.setCameraDisabled(admin, disabled)
                val observed = try {
                    dpm.getCameraDisabled(admin)
                } catch (_: Throwable) {
                    disabled
                }
                return Outcome.ok(mapOf("camera_disabled" to observed))
            }

            "statusBarDisabled" -> {
                requireDeviceOwner(role)?.let { return it }
                val disabled = if (release) false else asBool(value)
                    ?: return Outcome.err("invalid_value", "statusBarDisabled expects a boolean")
                val changed = dpm.setStatusBarDisabled(admin, disabled)
                if (!changed) return Outcome.err("operation_failed", "status bar could not be changed")
                return Outcome.ok(mapOf("status_bar_disabled" to disabled))
            }

            "usbFileTransferDisabled", "connectivity.usbFileTransferDisabled" -> {
                val disabled = if (release) false else asBool(value)
                    ?: return Outcome.err("invalid_value", "usbFileTransferDisabled expects a boolean")
                return applyUsbFileTransfer(context, dpm, admin, disabled, role)
            }

            "bluetoothDisabled", "connectivity.bluetoothDisabled" -> {
                requireDeviceOwner(role)?.let { return it }
                val disabled = if (release) false else asBool(value)
                    ?: return Outcome.err("invalid_value", "bluetoothDisabled expects a boolean")
                applyRestriction(dpm, admin, UserManager.DISALLOW_BLUETOOTH, disabled)
                return Outcome.ok(mapOf("bluetooth_disabled" to restrictionActive(dpm, admin, UserManager.DISALLOW_BLUETOOTH)))
            }

            "wifiDisabled", "connectivity.wifiDisabled" -> {
                requireDeviceOwner(role)?.let { return it }
                val disabled = if (release) false else asBool(value)
                    ?: return Outcome.err("invalid_value", "wifiDisabled expects a boolean")
                return applyWifiDisabled(context, dpm, admin, disabled)
            }

            "tetheringDisabled" -> {
                requireDeviceOwner(role)?.let { return it }
                val disabled = if (release) false else asBool(value)
                    ?: return Outcome.err("invalid_value", "tetheringDisabled expects a boolean")
                applyRestriction(dpm, admin, UserManager.DISALLOW_CONFIG_TETHERING, disabled)
                if (Build.VERSION.SDK_INT >= 33) {
                    applyRestriction(dpm, admin, "no_wifi_tethering", disabled)
                }
                return Outcome.ok(
                    mapOf(
                        "tethering_disabled" to restrictionActive(dpm, admin, UserManager.DISALLOW_CONFIG_TETHERING),
                    ),
                )
            }

            "keyguardDisabledFeatures" -> {
                val flags: Int
                if (release) {
                    flags = 0
                } else {
                    val tokens = asStringList(value)
                        ?: return Outcome.err("invalid_value", "keyguardDisabledFeatures expects a string array")
                    flags = DpmPureParsers.keyguardFeatureMask(tokens)
                        ?: return Outcome.err("invalid_value", "unknown keyguard feature")
                }
                dpm.setKeyguardDisabledFeatures(admin, flags)
                return Outcome.ok(mapOf("keyguard_disabled_features" to dpm.getKeyguardDisabledFeatures(admin)))
            }

            "biometrics.disabled" -> {
                val disabled = if (release) false else asBool(value)
                    ?: return Outcome.err("invalid_value", "biometrics.disabled expects a boolean")
                val mask = DpmPureParsers.keyguardBiometricMask()
                val current = dpm.getKeyguardDisabledFeatures(admin)
                val next = if (disabled) current or mask else current and mask.inv()
                dpm.setKeyguardDisabledFeatures(admin, next)
                return Outcome.ok(mapOf("biometrics_disabled" to ((dpm.getKeyguardDisabledFeatures(admin) and mask) != 0)))
            }

            "passwords.quality" -> {
                val quality = if (release) {
                    DevicePolicyManager.PASSWORD_QUALITY_UNSPECIFIED
                } else {
                    val text = asString(value) ?: return Outcome.err("invalid_value", "passwords.quality expects a string")
                    DpmPureParsers.passwordQuality(text)
                        ?: return Outcome.err("invalid_value", "unknown password quality")
                }
                dpm.setPasswordQuality(admin, quality)
                return Outcome.ok(mapOf("password_quality" to dpm.getPasswordQuality(admin)))
            }

            "passwords.minimumLength" -> {
                val length = if (release) 0 else asUInt(value)?.coerceAtMost(Int.MAX_VALUE.toLong())?.toInt()
                    ?: return Outcome.err("invalid_value", "passwords.minimumLength expects a non-negative integer")
                dpm.setPasswordMinimumLength(admin, length)
                return Outcome.ok(mapOf("password_minimum_length" to dpm.getPasswordMinimumLength(admin)))
            }

            "passwords.expirationTimeout" -> {
                val seconds = if (release) 0L else asUInt(value)
                    ?: return Outcome.err("invalid_value", "passwords.expirationTimeout expects a non-negative integer")
                dpm.setPasswordExpirationTimeout(admin, seconds * 1000L)
                return Outcome.ok(mapOf("password_expiration_timeout_ms" to dpm.getPasswordExpirationTimeout(admin)))
            }

            "passwords.historyLength" -> {
                val length = if (release) 0 else asUInt(value)?.coerceAtMost(Int.MAX_VALUE.toLong())?.toInt()
                    ?: return Outcome.err("invalid_value", "passwords.historyLength expects a non-negative integer")
                dpm.setPasswordHistoryLength(admin, length)
                return Outcome.ok(mapOf("password_history_length" to dpm.getPasswordHistoryLength(admin)))
            }

            "passwords.maxFailedAttempts", "storage.failedPasswordWipe" -> {
                val attempts = if (release) 0 else asUInt(value)?.coerceAtMost(Int.MAX_VALUE.toLong())?.toInt()
                    ?: return Outcome.err("invalid_value", setting + " expects a non-negative integer")
                dpm.setMaximumFailedPasswordsForWipe(admin, attempts)
                return Outcome.ok(mapOf("maximum_failed_passwords_for_wipe" to dpm.getMaximumFailedPasswordsForWipe(admin)))
            }

            "workProfile.passwordQuality" -> {
                requireWorkProfile(role)?.let { return it }
                val quality = if (release) {
                    DevicePolicyManager.PASSWORD_QUALITY_UNSPECIFIED
                } else {
                    val text = asString(value) ?: return Outcome.err("invalid_value", "workProfile.passwordQuality expects a string")
                    DpmPureParsers.passwordQuality(text)
                        ?: return Outcome.err("invalid_value", "unknown password quality")
                }
                dpm.setPasswordQuality(admin, quality)
                return Outcome.ok(mapOf("password_quality" to dpm.getPasswordQuality(admin)))
            }

            "workProfile.passwordExpirationTimeout" -> {
                requireWorkProfile(role)?.let { return it }
                val seconds = if (release) 0L else asUInt(value)
                    ?: return Outcome.err("invalid_value", "workProfile.passwordExpirationTimeout expects a non-negative integer")
                dpm.setPasswordExpirationTimeout(admin, seconds * 1000L)
                return Outcome.ok(mapOf("password_expiration_timeout_ms" to dpm.getPasswordExpirationTimeout(admin)))
            }

            "workProfile.maximumFailedPasswordsForWipe" -> {
                requireWorkProfile(role)?.let { return it }
                val attempts = if (release) 0 else asUInt(value)?.coerceAtMost(Int.MAX_VALUE.toLong())?.toInt()
                    ?: return Outcome.err("invalid_value", "workProfile.maximumFailedPasswordsForWipe expects a non-negative integer")
                dpm.setMaximumFailedPasswordsForWipe(admin, attempts)
                return Outcome.ok(mapOf("maximum_failed_passwords_for_wipe" to dpm.getMaximumFailedPasswordsForWipe(admin)))
            }

            "workProfile.crossProfileDataSharingDisabled" -> {
                requireDeviceOwner(role)?.let { return it }
                val disabled = if (release) false else asBool(value)
                    ?: return Outcome.err("invalid_value", "workProfile.crossProfileDataSharingDisabled expects a boolean")
                applyRestriction(dpm, admin, UserManager.DISALLOW_CROSS_PROFILE_COPY_PASTE, disabled)
                applyRestriction(dpm, admin, UserManager.DISALLOW_SHARE_INTO_MANAGED_PROFILE, disabled)
                dpm.setCrossProfileCallerIdDisabled(admin, disabled)
                dpm.setCrossProfileContactsSearchDisabled(admin, disabled)
                dpm.setBluetoothContactSharingDisabled(admin, disabled)
                return Outcome.ok(mapOf("cross_profile_data_sharing_disabled" to disabled))
            }

            "encryptionPolicy" -> {
                if (release) {
                    return Outcome.err("unsupported_setting", "encryptionPolicy cannot be released")
                }
                val policy = asString(value)
                    ?: return Outcome.err("invalid_value", "encryptionPolicy expects an enum string")
                if (policy != "ENABLED" && policy != "REQUIRED") {
                    return Outcome.err("invalid_value", "unknown encryption policy")
                }
                val status = dpm.setStorageEncryption(admin, true)
                if (status == DevicePolicyManager.ENCRYPTION_STATUS_UNSUPPORTED) {
                    return Outcome.err("unsupported_api", "storage encryption is not supported")
                }
                return Outcome.ok(mapOf("storage_encryption_status" to status))
            }

            "storage.disableDownload" -> {
                val disabled = if (release) false else asBool(value)
                    ?: return Outcome.err("invalid_value", "storage.disableDownload expects a boolean")
                applyRestriction(dpm, admin, UserManager.DISALLOW_INSTALL_UNKNOWN_SOURCES, disabled)
                return Outcome.ok(
                    mapOf(
                        "downloads_disabled" to restrictionActive(dpm, admin, UserManager.DISALLOW_INSTALL_UNKNOWN_SOURCES),
                    ),
                )
            }

            "appRestrictions" -> {
                val desired = if (release) emptyMap() else parseAppRestrictions(value)
                    ?: return Outcome.err("invalid_value", "appRestrictions expects an object keyed by package")
                val previous = parseStringArray(ledger.get(ledgerKey))
                val previousPackages = previous.toSet()
                val desiredPackages = desired.keys
                for (pkg in previousPackages - desiredPackages) {
                    dpm.setApplicationRestrictions(admin, pkg, Bundle())
                }
                for ((pkg, bundle) in desired) {
                    dpm.setApplicationRestrictions(admin, pkg, bundle)
                }
                if (release) ledger.remove(ledgerKey)
                else ledger.put(ledgerKey, JSONArray(desiredPackages.toList()).toString())
                return Outcome.ok(mapOf("packages" to desiredPackages.sorted()))
            }

            "allowedApps" -> {
                val allow = if (release) null else asStringList(value)
                    ?: return Outcome.err("invalid_value", "allowedApps expects a string array")
                val packages = launchablePackages(context)
                val previous = parseStringArray(ledger.get(ledgerKey))
                if (allow == null) {
                    val unsuspend = previous.filter { packageInstalled(context, it) }
                    if (unsuspend.isNotEmpty()) dpm.setPackagesSuspended(admin, unsuspend.toTypedArray(), false)
                    ledger.remove(ledgerKey)
                    return Outcome.ok(mapOf("suspended" to emptyList<String>()))
                }
                val invalid = allow.firstOrNull { !DpmPureParsers.validPackageName(it) }
                if (invalid != null) {
                    return Outcome.err("invalid_value", "allowedApps contains an invalid package name")
                }
                val allowSet = allow.toSet()
                val suspended = packages.filter { it !in allowSet }.sorted()
                val previousSet = previous.toSet()
                val toUnsuspend = (previousSet - suspended.toSet()).filter { packageInstalled(context, it) }
                if (toUnsuspend.isNotEmpty()) dpm.setPackagesSuspended(admin, toUnsuspend.toTypedArray(), false)
                if (suspended.isNotEmpty()) {
                    val failed = dpm.setPackagesSuspended(admin, suspended.toTypedArray(), true)
                    if (failed.isNotEmpty()) {
                        return Outcome.err("operation_failed", "some packages could not be suspended")
                    }
                }
                ledger.put(ledgerKey, JSONArray(suspended).toString())
                return Outcome.ok(mapOf("suspended" to suspended))
            }

            "blockedApps" -> {
                val desired = if (release) emptyList() else asStringList(value)
                    ?: return Outcome.err("invalid_value", "blockedApps expects a string array")
                val invalid = desired.firstOrNull { !DpmPureParsers.validPackageName(it) }
                if (invalid != null) {
                    return Outcome.err("invalid_value", "blockedApps contains an invalid package name")
                }
                val previous = parseStringArray(ledger.get(ledgerKey))
                val installed = desired.filter { packageInstalled(context, it) }.distinct()
                val toUnsuspend = (previous.toSet() - installed.toSet()).filter { packageInstalled(context, it) }
                if (toUnsuspend.isNotEmpty()) dpm.setPackagesSuspended(admin, toUnsuspend.toTypedArray(), false)
                if (installed.isNotEmpty()) {
                    val failed = dpm.setPackagesSuspended(admin, installed.toTypedArray(), true)
                    if (failed.isNotEmpty()) {
                        return Outcome.err("operation_failed", "some packages could not be suspended")
                    }
                }
                if (release) ledger.remove(ledgerKey)
                else ledger.put(ledgerKey, JSONArray(installed).toString())
                return Outcome.ok(mapOf("blocked" to installed))
            }

            "permissions.deny", "permissions.grant" -> {
                val grant = setting == "permissions.grant"
                val entries = if (release) emptyList() else asStringList(value)
                    ?: return Outcome.err("invalid_value", setting + " expects a string array")
                val previous = parseStringArray(ledger.get(ledgerKey))
                val desired = entries.toSet()
                val toClear = previous.filter { it !in desired }
                for (entry in toClear) {
                    val split = DpmPureParsers.splitPackagePermission(entry)
                        ?: return Outcome.err("invalid_value", "invalid package.permission entry")
                    dpm.setPermissionGrantState(
                        admin,
                        split.first,
                        split.second,
                        DevicePolicyManager.PERMISSION_GRANT_STATE_DEFAULT,
                    )
                }
                for (entry in entries) {
                    val split = DpmPureParsers.splitPackagePermission(entry)
                        ?: return Outcome.err("invalid_value", "invalid package.permission entry")
                    val state = if (grant) {
                        DevicePolicyManager.PERMISSION_GRANT_STATE_GRANTED
                    } else {
                        DevicePolicyManager.PERMISSION_GRANT_STATE_DENIED
                    }
                    val ok = dpm.setPermissionGrantState(admin, split.first, split.second, state)
                    if (!ok) {
                        return Outcome.err("operation_failed", "permission grant state was rejected")
                    }
                }
                if (release) ledger.remove(ledgerKey)
                else if (entries.isNotEmpty()) ledger.put(ledgerKey, JSONArray(entries).toString())
                return Outcome.ok(mapOf("entries" to entries))
            }

            "updates.freezePeriods" -> {
                requireDeviceOwner(role)?.let { return it }
                if (release) return releaseFreezePeriods(dpm, admin)
                val periods = parseFreezePeriods(value)
                    ?: return Outcome.err("invalid_value", "updates.freezePeriods expects freeze periods")
                return applyFreezePeriods(dpm, admin, periods)
            }

            "updates.installWindow" -> {
                requireDeviceOwner(role)?.let { return it }
                if (release) {
                    return applyInstallWindow(dpm, admin, null)
                }
                val window = parseInstallWindow(value)
                    ?: return Outcome.err("invalid_value", "updates.installWindow expects start and end times")
                return applyInstallWindow(dpm, admin, window)
            }

            "kiosk.allowedPackages" -> {
                requireDeviceOwner(role)?.let { return it }
                val packages = if (release) emptyList() else asStringList(value)
                    ?: return Outcome.err("invalid_value", "kiosk.allowedPackages expects a string array")
                val invalid = packages.firstOrNull { !DpmPureParsers.validPackageName(it) }
                if (invalid != null) {
                    return Outcome.err("invalid_value", "kiosk.allowedPackages contains an invalid package name")
                }
                val clean = packages.distinct().sorted()
                dpm.setLockTaskPackages(admin, clean.toTypedArray())
                return Outcome.ok(mapOf("lock_task_packages" to clean))
            }

            "kiosk.lockTask" -> {
                requireDeviceOwner(role)?.let { return it }
                val enabled = if (release) false else asBool(value)
                    ?: return Outcome.err("invalid_value", "kiosk.lockTask expects a boolean")
                dpm.setLockTaskFeatures(admin, DevicePolicyManager.LOCK_TASK_FEATURE_NONE)
                return Outcome.ok(
                    mapOf(
                        "lock_task" to enabled,
                        "lock_task_features" to dpm.getLockTaskFeatures(admin),
                    ),
                )
            }

            "wifi.networks" -> {
                val networks = if (release) emptyList() else parseWifiNetworks(value)
                    ?: return Outcome.err("invalid_value", "wifi.networks expects network definitions")
                return applyWifiNetworks(context, networks)
            }

            "vpn.alwaysOn" -> {
                requireDeviceOwner(role)?.let { return it }
                if (release) {
                    dpm.setAlwaysOnVpnPackage(admin, null, false)
                    return Outcome.ok(mapOf("vpn_package" to null))
                }
                val config = value as? JSONObject
                    ?: return Outcome.err("invalid_value", "vpn.alwaysOn expects an object")
                val pkg = config.optString("package", "").ifBlank { config.optString("package_name", "") }
                if (pkg.isBlank()) {
                    dpm.setAlwaysOnVpnPackage(admin, null, false)
                    return Outcome.ok(mapOf("vpn_package" to null))
                }
                if (!DpmPureParsers.validPackageName(pkg)) {
                    return Outcome.err("invalid_value", "invalid VPN package name")
                }
                val lockdown = config.optBoolean("lockdown", false)
                val allowlist = config.optJSONArray("allowed_packages") ?: config.optJSONArray("allowedApps")
                if (allowlist != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    val packages = LinkedHashSet<String>()
                    for (index in 0 until allowlist.length()) {
                        val item = allowlist.optString(index, "")
                        if (item.isNotBlank()) packages.add(item)
                    }
                    dpm.setAlwaysOnVpnPackage(admin, pkg, lockdown, packages)
                } else {
                    dpm.setAlwaysOnVpnPackage(admin, pkg, lockdown)
                }
                return Outcome.ok(
                    mapOf(
                        "vpn_package" to dpm.getAlwaysOnVpnPackage(admin),
                        "lockdown" to dpm.isAlwaysOnVpnLockdownEnabled(admin),
                    ),
                )
            }

            "proxy.global" -> {
                if (release) {
                    dpm.setRecommendedGlobalProxy(admin, null)
                    return Outcome.ok(mapOf("proxy" to null))
                }
                val proxy = parseProxy(value)
                    ?: return Outcome.err("invalid_value", "proxy.global expects host and port or pac_url")
                dpm.setRecommendedGlobalProxy(admin, proxy)
                return Outcome.ok(mapOf("proxy_set" to true))
            }

            "certificates.caCertificates" -> {
                val certs = if (release) emptyList() else asStringList(value)
                    ?: return Outcome.err("invalid_value", "certificates.caCertificates expects a string array")
                val decoded = certs.map { decodeCertificate(it) ?: return Outcome.err("invalid_value", "invalid CA certificate") }
                val previous = parseStringArray(ledger.get(ledgerKey)).toSet()
                val desiredB64 = certs.toSet()
                for (old in previous - desiredB64) {
                    val bytes = decodeCertificate(old) ?: continue
                    if (dpm.hasCaCertInstalled(admin, bytes)) {
                        dpm.uninstallCaCert(admin, bytes)
                    }
                }
                for ((index, cert) in certs.withIndex()) {
                    val bytes = decoded[index]
                    if (!dpm.hasCaCertInstalled(admin, bytes)) {
                        if (!dpm.installCaCert(admin, bytes)) {
                            return Outcome.err("operation_failed", "CA certificate was rejected")
                        }
                    }
                }
                if (release) ledger.remove(ledgerKey)
                else ledger.put(ledgerKey, JSONArray(certs).toString())
                return Outcome.ok(mapOf("installed" to certs.size))
            }

            "delegatedGrants" -> {
                requireDeviceOwner(role)?.let { return it }
                val grants = if (release) emptyMap() else parseDelegatedGrants(value)
                    ?: return Outcome.err("invalid_value", "delegatedGrants expects (package, scope) grants")
                val previous = parseDelegatedLedger(ledger.get(ledgerKey))
                val desiredPackages = grants.keys
                for (pkg in previous.keys - desiredPackages) {
                    dpm.setDelegatedScopes(admin, pkg, emptyList())
                }
                for ((pkg, scopes) in grants) {
                    dpm.setDelegatedScopes(admin, pkg, scopes.sorted())
                }
                if (release) ledger.remove(ledgerKey)
                else ledger.put(ledgerKey, JSONObject(grants.mapValues { it.value.toList() }).toString())
                return Outcome.ok(mapOf("grants" to grants.mapValues { it.value.sorted() }))
            }

            "management.maximumSyncIntervalMinutes" -> {
                val minutes = if (release) 60L else asUInt(value)
                    ?: return Outcome.err("invalid_value", "management.maximumSyncIntervalMinutes expects an integer")
                if (minutes < 1) return Outcome.err("invalid_value", "interval must be positive")
                ScheduleAdapter.schedulePeriodicSync(context, minutes)
                return Outcome.ok(mapOf("maximum_sync_interval_minutes" to minutes))
            }

            "management.requireStrongBox" -> {
                val required = if (release) false else asBool(value)
                    ?: return Outcome.err("invalid_value", "management.requireStrongBox expects a boolean")
                if (required && !PlatformBridge.hasStrongBox(context.packageManager)) {
                    return Outcome.err("unsupported_api", "StrongBox is not available on this device")
                }
                return Outcome.ok(mapOf("require_strongbox" to required))
            }

            "management.playIntegrityEnabled" -> {
                val enabled = if (release) false else asBool(value)
                    ?: return Outcome.err("invalid_value", "management.playIntegrityEnabled expects a boolean")
                if (enabled) {
                    if (!PlatformBridge.isPackageInstalled(context.packageManager, "com.google.android.gms")) {
                        return Outcome.err("play_services_missing", "Google Play Services is not installed")
                    }
                    return Outcome.err("unsupported_api", "Play Integrity integration is not enabled")
                }
                return Outcome.ok(mapOf("play_integrity_enabled" to false))
            }

            else -> return Outcome.err("unsupported_setting", "unknown setting")
        }
    }

    private fun requireDeviceOwner(role: String): Outcome? =
        if (role == ManagementRole.DEVICE_OWNER) null
        else Outcome.err("unsupported_scope", "setting requires device owner")

    private fun requireWorkProfile(role: String): Outcome? =
        if (role == ManagementRole.WORK_PROFILE) null
        else Outcome.err("unsupported_scope", "setting requires profile owner")

    private fun applyUsbFileTransfer(
        context: Context,
        dpm: DevicePolicyManager,
        admin: ComponentName,
        disabled: Boolean,
        role: String,
    ): Outcome {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            if (disabled && !dpm.canUsbDataSignalingBeDisabled()) {
                return Outcome.err("unsupported_api", "USB data signaling cannot be disabled")
            }
            if (role != ManagementRole.DEVICE_OWNER && role != ManagementRole.WORK_PROFILE) {
                return Outcome.err("unsupported_scope", "requires device or profile owner")
            }
            dpm.setUsbDataSignalingEnabled(!disabled)
            return Outcome.ok(mapOf("usb_file_transfer_disabled" to !dpm.isUsbDataSignalingEnabled()))
        }
        applyRestriction(dpm, admin, UserManager.DISALLOW_USB_FILE_TRANSFER, disabled)
        return Outcome.ok(
            mapOf(
                "usb_file_transfer_disabled" to restrictionActive(dpm, admin, UserManager.DISALLOW_USB_FILE_TRANSFER),
            ),
        )
    }

    private fun applyWifiDisabled(
        context: Context,
        dpm: DevicePolicyManager,
        admin: ComponentName,
        disabled: Boolean,
    ): Outcome {
        applyRestriction(dpm, admin, UserManager.DISALLOW_CHANGE_WIFI_STATE, disabled)
        val changed = try {
            dpm.setGlobalSetting(admin, Settings.Global.WIFI_ON, if (disabled) "0" else "1")
            true
        } catch (_: SecurityException) {
            false
        }
        if (disabled && !changed && !restrictionActive(dpm, admin, UserManager.DISALLOW_CHANGE_WIFI_STATE)) {
            return Outcome.err("unsupported_api", "Wi-Fi cannot be disabled on this device")
        }
        return Outcome.ok(
            mapOf(
                "wifi_disabled" to restrictionActive(dpm, admin, UserManager.DISALLOW_CHANGE_WIFI_STATE),
                "wifi_setting_changed" to changed,
            ),
        )
    }

    private fun applyRestriction(dpm: DevicePolicyManager, admin: ComponentName, key: String, enabled: Boolean) {
        if (enabled) dpm.addUserRestriction(admin, key) else dpm.clearUserRestriction(admin, key)
    }

    private fun restrictionActive(dpm: DevicePolicyManager, admin: ComponentName, key: String): Boolean =
        try {
            dpm.getUserRestrictions(admin).getBoolean(key, false)
        } catch (_: Throwable) {
            false
        }

    private fun asBool(value: Any?): Boolean? = value as? Boolean

    private fun asString(value: Any?): String? = value as? String

    private fun asStringList(value: Any?): List<String>? {
        val array = value as? JSONArray ?: return null
        val result = ArrayList<String>(array.length())
        for (index in 0 until array.length()) {
            val item = array.opt(index) as? String ?: return null
            result.add(item)
        }
        return result
    }

    private fun asUInt(value: Any?): Long? {
        val number = value as? Number ?: return null
        val double = number.toDouble()
        if (double < 0 || double != Math.floor(double) || double > Long.MAX_VALUE.toDouble()) return null
        return number.toLong()
    }

    private fun parseStringArray(raw: String?): List<String> {
        if (raw.isNullOrBlank()) return emptyList()
        return try {
            val array = JSONArray(raw)
            val result = ArrayList<String>(array.length())
            for (index in 0 until array.length()) {
                val item = array.opt(index)
                if (item is String) result.add(item)
            }
            result
        } catch (_: JSONException) {
            emptyList()
        }
    }

    private fun parseAppRestrictions(value: Any?): Map<String, Bundle>? {
        val obj = value as? JSONObject ?: return null
        val result = LinkedHashMap<String, Bundle>()
        val singlePackage = obj.optString("package", "")
        val singleRestrictions = obj.optJSONObject("restrictions")
        if (singlePackage.isNotBlank() && singleRestrictions != null) {
            if (!DpmPureParsers.validPackageName(singlePackage)) return null
            result[singlePackage] = bundleFromJson(singleRestrictions)
            return result
        }
        val keys = obj.keys()
        while (keys.hasNext()) {
            val key = keys.next()
            val child = obj.opt(key)
            if (child is JSONObject && DpmPureParsers.validPackageName(key)) {
                result[key] = bundleFromJson(child)
            } else if (DpmPureParsers.validPackageName(key)) {
                return null
            } else {
                val split = DpmPureParsers.splitPackageKey(key) ?: return null
                val bundle = result.getOrPut(split.first) { Bundle() }
                putBundleValue(bundle, split.second, child)
            }
        }
        return result
    }

    private fun bundleFromJson(obj: JSONObject): Bundle {
        val bundle = Bundle()
        val keys = obj.keys()
        while (keys.hasNext()) {
            val key = keys.next()
            putBundleValue(bundle, key, obj.opt(key))
        }
        return bundle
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
                val strings = ArrayList<String>()
                var allStrings = true
                for (index in 0 until value.length()) {
                    val item = value.opt(index)
                    if (item is String) strings.add(item) else allStrings = false
                }
                if (allStrings) {
                    bundle.putStringArrayList(key, strings)
                } else {
                    val ints = ArrayList<Int>()
                    var allInts = true
                    for (index in 0 until value.length()) {
                        val item = value.opt(index)
                        if (item is Number && item.toDouble() == Math.floor(item.toDouble())) ints.add(item.toInt()) else allInts = false
                    }
                    if (allInts) bundle.putIntegerArrayList(key, ints)
                    else bundle.putString(key, value.toString())
                }
            }
            else -> bundle.putString(key, value.toString())
        }
    }

    private fun launchablePackages(context: Context): List<String> {
        val intent = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
        val activities = context.packageManager.queryIntentActivities(intent, 0)
        val own = context.packageName
        return activities.map { it.activityInfo.packageName }
            .filter { it != own }
            .distinct()
            .sorted()
    }

    private fun packageInstalled(context: Context, packageName: String): Boolean =
        try {
            context.packageManager.getPackageInfo(packageName, 0)
            true
        } catch (_: PackageManager.NameNotFoundException) {
            false
        }

    private fun parseFreezePeriods(value: Any?): List<FreezePeriod>? {
        val array: JSONArray = when (value) {
            is JSONArray -> value
            is JSONObject -> value.optJSONArray("periods")
                ?: value.optJSONArray("freeze_periods")
                ?: value.optJSONArray("freezePeriods")
                ?: return null
            else -> return null
        }
        val periods = ArrayList<FreezePeriod>(array.length())
        for (index in 0 until array.length()) {
            val item = array.optJSONObject(index) ?: return null
            val start = parseMonthDayValue(item.opt("start") ?: item.opt("start_month_day")) ?: return null
            val end = parseMonthDayValue(item.opt("end") ?: item.opt("end_month_day")) ?: return null
            periods.add(FreezePeriod(start, end))
        }
        return periods
    }

    private fun parseMonthDayValue(value: Any?): MonthDay? {
        if (value is String) return DpmPureParsers.parseMonthDay(value)
        if (value is JSONObject) {
            val month = value.optInt("month", 0)
            val day = value.optInt("day", 0)
            if (month in 1..12 && day in 1..31) {
                return try {
                    MonthDay.of(month, day)
                } catch (_: Exception) {
                    null
                }
            }
        }
        return null
    }

    private fun applyFreezePeriods(
        dpm: DevicePolicyManager,
        admin: ComponentName,
        periods: List<FreezePeriod>,
    ): Outcome {
        val current = dpm.getSystemUpdatePolicy()
        val policy = when (current?.policyType) {
            SystemUpdatePolicy.TYPE_INSTALL_WINDOWED -> SystemUpdatePolicy.createWindowedInstallPolicy(
                current.installWindowStart,
                current.installWindowEnd,
            )
            else -> SystemUpdatePolicy.createPostponeInstallPolicy()
        }.setFreezePeriods(periods)
        dpm.setSystemUpdatePolicy(admin, policy)
        return Outcome.ok(describeUpdatePolicy(dpm))
    }

    private fun releaseFreezePeriods(dpm: DevicePolicyManager, admin: ComponentName): Outcome {
        val current = dpm.getSystemUpdatePolicy()
        val policy = if (current?.policyType == SystemUpdatePolicy.TYPE_INSTALL_WINDOWED) {
            SystemUpdatePolicy.createWindowedInstallPolicy(
                current.installWindowStart,
                current.installWindowEnd,
            ).setFreezePeriods(emptyList())
        } else {
            SystemUpdatePolicy.createAutomaticInstallPolicy()
        }
        dpm.setSystemUpdatePolicy(admin, policy)
        return Outcome.ok(describeUpdatePolicy(dpm))
    }

    private fun applyInstallWindow(
        dpm: DevicePolicyManager,
        admin: ComponentName,
        window: Pair<Int, Int>?,
    ): Outcome {
        val current = dpm.getSystemUpdatePolicy()
        val freeze = current?.freezePeriods ?: emptyList()
        val policy = if (window == null) {
            if (freeze.isEmpty()) {
                SystemUpdatePolicy.createAutomaticInstallPolicy()
            } else {
                SystemUpdatePolicy.createPostponeInstallPolicy().setFreezePeriods(freeze)
            }
        } else {
            SystemUpdatePolicy.createWindowedInstallPolicy(window.first, window.second)
                .setFreezePeriods(freeze)
        }
        dpm.setSystemUpdatePolicy(admin, policy)
        return Outcome.ok(describeUpdatePolicy(dpm))
    }

    private fun parseInstallWindow(value: Any?): Pair<Int, Int>? {
        val obj = value as? JSONObject ?: return null
        val start = parseWindowTime(obj.opt("start") ?: obj.opt("start_minutes") ?: obj.opt("startMinutes"))
            ?: return null
        val end = parseWindowTime(obj.opt("end") ?: obj.opt("end_minutes") ?: obj.opt("endMinutes"))
            ?: return null
        if (start == end) return null
        return start to end
    }

    private fun parseWindowTime(value: Any?): Int? = when (value) {
        is Number -> {
            val minutes = value.toInt()
            if (minutes in 0..1439) minutes else null
        }
        is String -> DpmPureParsers.parseTimeOfDay(value) ?: value.toIntOrNull()?.takeIf { it in 0..1439 }
        else -> null
    }

    private fun describeUpdatePolicy(dpm: DevicePolicyManager): Map<String, Any?> {
        val policy = dpm.getSystemUpdatePolicy()
        return mapOf(
            "policy_type" to policy?.policyType,
            "install_window_start" to policy?.installWindowStart,
            "install_window_end" to policy?.installWindowEnd,
            "freeze_periods" to policy?.freezePeriods?.size,
        )
    }

    private data class WifiDefinition(
        val ssid: String,
        val security: String,
        val password: String?,
        val hidden: Boolean,
    )

    private fun parseWifiNetworks(value: Any?): List<WifiDefinition>? {
        val array = when (value) {
            is JSONArray -> value
            is JSONObject -> value.optJSONArray("networks") ?: return null
            else -> return null
        }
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

    private fun firstString(obj: JSONObject, vararg keys: String): String? {
        for (key in keys) {
            val value = obj.optString(key, "")
            if (value.isNotEmpty()) return value
        }
        return null
    }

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
                "wpa2" -> {
                    val password = definition.password
                        ?: return Outcome.err("invalid_value", "WPA2 network requires a password")
                    builder.setWpa2Passphrase(password)
                }
                "wpa3" -> {
                    val password = definition.password
                        ?: return Outcome.err("invalid_value", "WPA3 network requires a password")
                    builder.setWpa3Passphrase(password)
                }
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
        if (existing.isNotEmpty()) {
            val removed = wifiManager.removeNetworkSuggestions(existing)
            if (removed != WifiManager.STATUS_NETWORK_SUGGESTIONS_SUCCESS) {
                return Outcome.err("operation_failed", "could not remove existing Wi-Fi suggestions")
            }
        }
        if (suggestions.isNotEmpty()) {
            val status = wifiManager.addNetworkSuggestions(suggestions)
            if (status != WifiManager.STATUS_NETWORK_SUGGESTIONS_SUCCESS) {
                return Outcome.err("operation_failed", "Wi-Fi suggestions were rejected (status " + status + ")")
            }
        }
        return Outcome.ok(mapOf("network_count" to suggestions.size))
    }

    private fun parseProxy(value: Any?): ProxyInfo? {
        val obj = value as? JSONObject ?: return null
        val pacUrl = firstString(obj, "pac_url", "pacUrl")
        if (!pacUrl.isNullOrBlank()) {
            return try {
                ProxyInfo.buildPacProxy(Uri.parse(pacUrl))
            } catch (_: Exception) {
                null
            }
        }
        val host = firstString(obj, "host") ?: return null
        val port = obj.optInt("port", -1)
        if (port !in 1..65535) return null
        val exclusions = obj.optJSONArray("exclusions")
            ?: obj.optJSONArray("exclusion_list")
            ?: obj.optJSONArray("exclusionList")
        val list = ArrayList<String>()
        if (exclusions != null) {
            for (index in 0 until exclusions.length()) {
                val item = exclusions.optString(index, "")
                if (item.isNotEmpty()) list.add(item)
            }
        }
        return try {
            ProxyInfo.buildDirectProxy(host, port, list)
        } catch (_: Exception) {
            null
        }
    }

    private fun decodeCertificate(text: String): ByteArray? {
        val trimmed = text.trim()
        if (trimmed.isEmpty()) return null
        return try {
            if (trimmed.contains("BEGIN CERTIFICATE")) {
                val body = trimmed
                    .lineSequence()
                    .filter { !it.startsWith("-----") && it.isNotBlank() }
                    .joinToString("")
                Base64.getDecoder().decode(body)
            } else {
                Base64.getDecoder().decode(trimmed)
            }
        } catch (_: IllegalArgumentException) {
            null
        }
    }

    private fun parseDelegatedGrants(value: Any?): Map<String, Set<String>>? {
        val array = when (value) {
            is JSONArray -> value
            is JSONObject -> value.optJSONArray("grants") ?: return null
            else -> return null
        }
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
        return try {
            val obj = JSONObject(raw)
            val result = LinkedHashMap<String, List<String>>()
            val keys = obj.keys()
            while (keys.hasNext()) {
                val key = keys.next()
                val array = obj.optJSONArray(key) ?: continue
                val scopes = ArrayList<String>()
                for (index in 0 until array.length()) {
                    val item = array.optString(index, "")
                    if (item.isNotEmpty()) scopes.add(item)
                }
                result[key] = scopes
            }
            result
        } catch (_: JSONException) {
            emptyMap()
        }
    }
}
