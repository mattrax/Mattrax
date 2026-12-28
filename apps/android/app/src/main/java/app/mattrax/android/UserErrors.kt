package app.mattrax.android

/** Plain-language error copy with concise technical detail for IT administrators. */
data class UserErrorCopy(
    val title: String,
    val message: String,
)

/**
 * Turns stable engine/platform error codes into actionable copy. Simple input
 * and connectivity fixes stay short; other errors end with the stable code and
 * technical detail so an IT administrator can debug from the same screen.
 */
object UserErrors {
    fun describe(rawCode: String?, detail: String? = null): UserErrorCopy? {
        val code = rawCode?.trim().orEmpty()
        if (code.isEmpty()) return null

        val (title, action) = when (code) {
            "discovery_not_found", "dns_not_found" ->
                "We couldn't find your organisation" to
                    "Check that your work email address is correct."
            "invalid_email" ->
                "Check your work email" to
                    "Enter your full work email address, like name@company.com, and try again."
            "discovery_domain_mismatch", "invalid_discovery", "invalid_host",
            "key_pin_mismatch", "server_key_mismatch", "server_mismatch", "invalid_server_key",
            "invalid_envelope", "invalid_proof", "invalid_device_key", "tls_config",
            "tls_handshake" ->
                "We couldn't verify your organisation's Mattrax server" to
                    "Try again in a moment."
            "offline" ->
                "You're offline" to
                    "Connect to Wi-Fi or mobile data, then try again."
            "network_timeout" ->
                "The connection timed out" to
                    "Check your internet connection and try again."
            "network_connect", "network_read", "network_write", "network_eof" ->
                "We couldn't connect to Mattrax" to
                    "Check your internet connection and try again."
            "enrollment_denied" ->
                "Enrollment wasn't confirmed" to
                    "Sign in with an account that can confirm this device and try again."
            "enrollment_expired" ->
                "This enrollment request expired" to
                    "Start again with a fresh enrollment link or QR code."
            "enrollment_state_mismatch", "enrollment_session_mismatch", "invalid_enroll_callback",
            "no_enrollment_in_progress", "invalid_enrollment", "enrollment_failed",
            "tenant_mismatch", "mode_mismatch" ->
                "We couldn't finish setting up this device" to
                    "Start again from the beginning."
            "enrollment_not_found" ->
                "This enrollment link isn't valid any more" to
                    "Ask your administrator for the current enrollment link or QR code."
            "android_enrollment_disabled" ->
                "Your organisation hasn't turned on Android enrollment" to
                    "Ask your administrator to turn it on, then try again."
            "invalid_enroll_uri", "invalid_provisioning_extras" ->
                "This enrollment link isn't valid" to
                    "You'll need a fresh enrollment link or QR code."
            "mode_not_supported", "mode_required" ->
                "This setup option isn't available" to
                    "Choose a different setup option."
            "management_role_required", "management_role_mismatch" ->
                "This device isn't ready for Mattrax" to
                    "It needs to be set up as a work profile or company-owned device first."
            "user_unenroll_disabled" ->
                "This device can't be removed here" to
                    "Only your organisation can remove it from Mattrax."
            "not_enrolled" ->
                "This device isn't set up yet" to
                    "Finish setting up this device first, then try again."
            "invalid_url" ->
                "The sign-in link isn't secure" to
                    "Mattrax only opens secure HTTPS links. You'll need a fresh enrollment link."
            "missing_declaration", "invalid_response", "invalid_json" ->
                "Your organisation's Mattrax server sent invalid information" to
                    "Try again."
            "engine_unavailable", "invalid_snapshot" ->
                "Mattrax couldn't start on this device" to
                    "Reinstall the latest version of Mattrax and try again."
            "runtime", "state_poisoned", "storage_poisoned", "storage_open", "storage_read",
            "storage_write", "storage_corrupt", "storage_io", "storage_schema",
            "platform_bridge", "internal_error" ->
                "Mattrax hit a problem on this device" to
                    "Restart the app and try again."
            "key_not_found", "key_encoding", "key_generation_failed", "invalid_keystore" ->
                "This device's management credentials are missing" to
                    "This device may need to be set up again."
            "sse_unauthorized" ->
                "This device's management connection was refused" to
                    "This device may need to be set up again."
            "conflicting-settings" ->
                "Some of your organisation's settings conflict" to
                    "Your device policy needs to be fixed before it can be applied."
            "unsupported_android_version", "unsupported_management_mode" ->
                "Part of your organisation's policy isn't supported on this device" to
                    "The policy or this device's Android setup may need updating."
            "operation_failed", "unsupported_scope", "unsupported_api", "unsupported_setting",
            "invalid_request", "invalid_value", "install_failed", "checksum_mismatch",
            "file_not_found", "unsupported_provider", "managed_google_play_unavailable",
            "play_services_missing", "play_store_missing", "package_installer_unavailable",
            "device_info_unavailable" ->
                "This device couldn't apply your organisation's settings" to
                    "Try again."
            else -> when {
                code.startsWith("http_") -> describeHttp(code)
                code.startsWith("unknown_setting:") || code.startsWith("invalid_setting_value:") ->
                    "Part of your organisation's policy isn't valid" to
                        "The device policy needs to be checked before this device can apply it."
                else ->
                    "Something went wrong" to
                        "Try again."
            }
        }

        val showTechnical = code !in setOf("invalid_email", "offline", "not_enrolled")
        if (!showTechnical) return UserErrorCopy(title, action)

        val technical = if (detail.isNullOrBlank()) {
            code
        } else {
            "$code — ${detail.trim().trimEnd('.')}"
        }
        return UserErrorCopy(
            title = title,
            message = "$action Still stuck? Ask your IT administrator and mention: $technical.",
        )
    }

    private fun describeHttp(code: String): Pair<String, String> {
        val status = code.removePrefix("http_").toIntOrNull()
        return when {
            status == 404 ->
                "We couldn't reach your organisation's Mattrax server" to
                    "The server address may be wrong or unavailable."
            status == 401 || status == 403 ->
                "Your organisation's Mattrax server refused the request" to
                    "This device may not be allowed to enroll."
            status == 429 ->
                "Too many attempts" to
                    "Wait a few minutes and try again."
            status != null && status >= 500 ->
                "Your organisation's Mattrax server had a problem" to
                    "Try again shortly."
            else ->
                "Your organisation's Mattrax server returned an error" to
                    "Try again."
        }
    }
}
