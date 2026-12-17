package app.mattrax.mdm

import android.app.admin.DevicePolicyManager
import java.time.MonthDay

/** Pure value parsing and validation used by the DPM adapter; unit-testable. */
object DpmPureParsers {
    private val PACKAGE_PATTERN = Regex("[A-Za-z][A-Za-z0-9_]*(\\.[A-Za-z][A-Za-z0-9_]*)+")
    private val TIME_PATTERN = Regex("^(\\d{1,2}):(\\d{2})$")
    private val LONG_DATE_PATTERN = Regex("^\\d{4}-(\\d{2})-(\\d{2})$")
    private val SHORT_DATE_PATTERN = Regex("^(\\d{2})-(\\d{2})$")

    private val PASSWORD_QUALITIES = mapOf(
        "UNSPECIFIED" to DevicePolicyManager.PASSWORD_QUALITY_UNSPECIFIED,
        "SOMETHING" to DevicePolicyManager.PASSWORD_QUALITY_SOMETHING,
        "NUMERIC" to DevicePolicyManager.PASSWORD_QUALITY_NUMERIC,
        "ALPHABETIC" to DevicePolicyManager.PASSWORD_QUALITY_ALPHABETIC,
        "ALPHANUMERIC" to DevicePolicyManager.PASSWORD_QUALITY_ALPHANUMERIC,
        "COMPLEX" to DevicePolicyManager.PASSWORD_QUALITY_COMPLEX,
    )

    private val DELEGATION_SCOPES = mapOf(
        "app_restrictions" to DevicePolicyManager.DELEGATION_APP_RESTRICTIONS,
        "block_uninstall" to DevicePolicyManager.DELEGATION_BLOCK_UNINSTALL,
        "cert_install" to DevicePolicyManager.DELEGATION_CERT_INSTALL,
        "cert_selection" to DevicePolicyManager.DELEGATION_CERT_SELECTION,
        "enable_system_app" to DevicePolicyManager.DELEGATION_ENABLE_SYSTEM_APP,
        "install_existing_package" to DevicePolicyManager.DELEGATION_INSTALL_EXISTING_PACKAGE,
        "keep_uninstalled_packages" to DevicePolicyManager.DELEGATION_KEEP_UNINSTALLED_PACKAGES,
        "network_logging" to DevicePolicyManager.DELEGATION_NETWORK_LOGGING,
        "permission_grant" to DevicePolicyManager.DELEGATION_PERMISSION_GRANT,
        "security_logging" to DevicePolicyManager.DELEGATION_SECURITY_LOGGING,
        "package_access" to DevicePolicyManager.DELEGATION_PACKAGE_ACCESS,
    )

    fun validPackageName(name: String): Boolean = PACKAGE_PATTERN.matches(name)

    /**
     * Splits a permission entry in one of the accepted forms:
     * package:permission, package|permission, package/permission,
     * package android.permission.X, or package.android.permission.X.
     */
    fun splitPackagePermission(entry: String): Pair<String, String>? {
        val text = entry.trim()
        if (text.isEmpty()) return null
        fun splitAt(index: Int, separatorLength: Int, trim: Boolean): Pair<String, String>? {
            val pkg = text.substring(0, index).let { if (trim) it.trim() else it }
            val permission = text.substring(index + separatorLength).let { if (trim) it.trim() else it }
            return if (validPackageName(pkg) && permission.contains(".")) pkg to permission else null
        }
        for (separator in listOf("::", ":", "|", "/")) {
            val index = text.indexOf(separator)
            if (index > 0) splitAt(index, separator.length, trim = true)?.let { return it }
        }
        val space = text.indexOf(' ')
        if (space > 0) splitAt(space, 1, trim = true)?.let { return it }
        val androidPermission = text.indexOf(".android.permission.")
        if (androidPermission > 0) splitAt(androidPermission, 1, trim = false)?.let { return it }
        val customPermission = text.indexOf(".permission.")
        if (customPermission > 0) {
            val pkg = text.substring(0, customPermission)
            if (validPackageName(pkg)) return pkg to text
        }
        return null
    }

    /** Splits an arbitrary app restriction entry in package:key or package.key form. */
    fun splitPackageKey(entry: String): Pair<String, String>? {
        val text = entry.trim()
        fun pair(pkg: String, key: String): Pair<String, String>? =
            if (validPackageName(pkg) && key.isNotEmpty()) pkg to key else null
        val colon = text.indexOf(':')
        if (colon > 0) pair(text.substring(0, colon).trim(), text.substring(colon + 1).trim())?.let { return it }
        val lastDot = text.lastIndexOf('.')
        if (lastDot > 0 && lastDot < text.length - 1) {
            pair(text.substring(0, lastDot), text.substring(lastDot + 1))?.let { return it }
        }
        return null
    }

    /** Normalises a registry Wi-Fi security label to a builder strategy. */
    fun normalizeWifiSecurity(security: String): String? {
        val normalized = security.lowercase().filter { it.isLetterOrDigit() }
        return when (normalized) {
            "open", "none" -> "open"
            "wep" -> "wep"
            "wpa", "wpa2", "psk", "wpa2psk", "wpa2personal" -> "wpa2"
            "wpa3", "sae", "wpa3sae", "wpa3personal" -> "wpa3"
            "wpa2wpa3", "wpa3wpa2", "transition", "transitionmode", "wpa2wpa3personal" -> "transition"
            else -> null
        }
    }

    fun parseTimeOfDay(text: String): Int? {
        val match = TIME_PATTERN.matchEntire(text.trim()) ?: return null
        val hour = match.groupValues[1].toIntOrNull() ?: return null
        val minute = match.groupValues[2].toIntOrNull() ?: return null
        if (hour !in 0..23 || minute !in 0..59) return null
        return hour * 60 + minute
    }

    fun parseMonthDay(text: String): MonthDay? {
        val trimmed = text.trim()
        val match = LONG_DATE_PATTERN.matchEntire(trimmed) ?: SHORT_DATE_PATTERN.matchEntire(trimmed) ?: return null
        val month = match.groupValues[1].toIntOrNull() ?: return null
        val day = match.groupValues[2].toIntOrNull() ?: return null
        return try { MonthDay.of(month, day) } catch (_: Exception) { null }
    }

    fun keyguardFeatureMask(tokens: List<String>): Int? {
        var mask = 0
        for (raw in tokens) {
            val token = raw.lowercase().removePrefix("keyguard_disable_").filter { it.isLetterOrDigit() }
            val bit = when (token) {
                "none" -> DevicePolicyManager.KEYGUARD_DISABLE_FEATURES_NONE
                "all", "featuresall" -> DevicePolicyManager.KEYGUARD_DISABLE_FEATURES_ALL
                "widgets", "widgetsall" -> DevicePolicyManager.KEYGUARD_DISABLE_WIDGETS_ALL
                "securenotifications" -> DevicePolicyManager.KEYGUARD_DISABLE_SECURE_NOTIFICATIONS
                "unredactednotifications" -> DevicePolicyManager.KEYGUARD_DISABLE_UNREDACTED_NOTIFICATIONS
                "securecamera" -> DevicePolicyManager.KEYGUARD_DISABLE_SECURE_CAMERA
                "trustagents" -> DevicePolicyManager.KEYGUARD_DISABLE_TRUST_AGENTS
                "fingerprint" -> DevicePolicyManager.KEYGUARD_DISABLE_FINGERPRINT
                "face" -> DevicePolicyManager.KEYGUARD_DISABLE_FACE
                "iris" -> DevicePolicyManager.KEYGUARD_DISABLE_IRIS
                "biometrics" -> keyguardBiometricMask()
                // Deprecated Android flag that never had any effect; accept as a
                // no-op so existing policy documents remain valid.
                "remoteinput" -> 0
                "shortcuts", "shortcutsall" -> DevicePolicyManager.KEYGUARD_DISABLE_SHORTCUTS_ALL
                else -> return null
            }
            mask = mask or bit
        }
        return mask
    }

    fun passwordQuality(value: String): Int? = PASSWORD_QUALITIES[value.uppercase()]

    fun delegationScope(value: String): String? {
        val trimmed = value.trim()
        if (trimmed.startsWith("delegation-")) return trimmed
        return DELEGATION_SCOPES[trimmed.lowercase().replace('-', '_')]
    }

    fun keyguardBiometricMask(): Int =
        DevicePolicyManager.KEYGUARD_DISABLE_FINGERPRINT or
            DevicePolicyManager.KEYGUARD_DISABLE_FACE or
            DevicePolicyManager.KEYGUARD_DISABLE_IRIS
}
