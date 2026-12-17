package app.mattrax.android

/** Plain-language error copy plus the technical detail an IT administrator needs. */
data class UserErrorCopy(
    val title: String,
    val message: String,
    val supportText: String,
)

/**
 * Turns stable engine/platform error codes into actionable user-facing copy.
 * The raw code and technical detail stay available for IT administrators.
 */
object UserErrors {
    fun describe(rawCode: String?, detail: String? = null): UserErrorCopy? {
        val code = rawCode?.trim().orEmpty()
        if (code.isEmpty()) return null

        val (title, message) = when (code) {
            "discovery_not_found", "dns_not_found" ->
                "We couldn't find your organisation" to
                    "Check that your work email address is correct. If it is, ask your IT administrator to check your organisation's Mattrax setup."
            "invalid_email" ->
                "Check your work email" to
                    "Enter your full work email address, like name@company.com, and try again."
            "discovery_domain_mismatch", "invalid_discovery", "invalid_host", "invalid_root_ca",
            "root_not_self_signed", "root_signature_invalid", "ca_pin_mismatch",
            "invalid_certificate", "invalid_certificate_pem", "tls_config", "tls_handshake" ->
                "We couldn't verify your organisation's Mattrax server" to
                    "We couldn't make a secure connection to your organisation's Mattrax server. Try again, and ask your IT administrator to check your organisation's Mattrax setup."
            "offline" ->
                "You're offline" to
                    "Connect to Wi-Fi or mobile data, then try again."
            "network_timeout" ->
                "The connection timed out" to
                    "Check your internet connection and try again. If this keeps happening, ask your IT administrator."
            "network_connect", "network_read", "network_write", "network_eof" ->
                "We couldn't connect to Mattrax" to
                    "Check your internet connection and try again. If this keeps happening, ask your IT administrator."
            "enrollment_denied" ->
                "Enrollment wasn't approved" to
                    "Sign in with an account that can approve this device, or ask your IT administrator to approve it, then try again."
            "enrollment_expired" ->
                "This enrollment request expired" to
                    "Start again. If you still can't enroll, ask your IT administrator for a fresh enrollment link or QR code."
            "enrollment_state_mismatch", "enrollment_session_mismatch", "invalid_enroll_callback",
            "no_enrollment_in_progress", "invalid_enrollment", "enrollment_failed",
            "tenant_mismatch", "mode_mismatch" ->
                "We couldn't finish setting up this device" to
                    "Start again from the beginning. If it still fails, ask your IT administrator for a fresh enrollment link or QR code."
            "invalid_enroll_uri", "invalid_provisioning_extras" ->
                "This enrollment link isn't valid" to
                    "Ask your IT administrator for a new enrollment link or QR code, then try again."
            "mode_not_supported", "mode_required" ->
                "This setup option isn't available" to
                    "Choose a different setup option. If you're not sure which one to use, ask your IT administrator."
            "management_role_required", "management_role_mismatch" ->
                "This device isn't ready for Mattrax" to
                    "Ask your IT administrator to set this device up as a work profile or a company-owned device, then try again."
            "user_unenroll_disabled" ->
                "This device can't be removed here" to
                    "Ask your IT administrator to remove this device from Mattrax."
            "not_enrolled" ->
                "This device isn't set up yet" to
                    "Finish setting up this device first, then try again."
            "invalid_url" ->
                "The sign-in link isn't secure" to
                    "Ask your IT administrator for a fresh enrollment link. Mattrax only opens secure HTTPS links."
            "missing_declaration", "invalid_response", "invalid_json" ->
                "Your organisation's Mattrax server sent invalid information" to
                    "Try again. If it keeps happening, ask your IT administrator to check the server."
            "engine_unavailable", "invalid_snapshot" ->
                "Mattrax couldn't start on this device" to
                    "Reinstall the latest version of Mattrax and try again. If it still doesn't work, ask your IT administrator to help."
            "runtime", "state_poisoned", "storage_poisoned", "storage_open", "storage_read",
            "storage_write", "storage_corrupt", "storage_io", "storage_schema",
            "platform_bridge", "internal_error" ->
                "Mattrax hit a problem on this device" to
                    "Restart the app and try again. If it keeps happening, ask your IT administrator to help reinstall or re-enroll the device."
            "key_not_found", "key_encoding", "key_generation_failed", "invalid_keystore" ->
                "This device's management credentials are missing" to
                    "Ask your IT administrator to re-enroll this device."
            "sse_unauthorized" ->
                "This device's management connection was refused" to
                    "Ask your IT administrator to check that this device is still enrolled."
            "conflicting-settings" ->
                "Some of your organisation's settings conflict" to
                    "Ask your IT administrator to fix the device policy, then try again."
            "unsupported_android_version", "unsupported_management_mode" ->
                "Part of your organisation's policy isn't supported on this device" to
                    "Ask your IT administrator to update the policy or this device's Android setup."
            "operation_failed", "unsupported_scope", "unsupported_api", "unsupported_setting",
            "invalid_request", "invalid_value", "install_failed", "checksum_mismatch",
            "file_not_found", "unsupported_provider", "managed_google_play_unavailable",
            "play_services_missing", "play_store_missing", "package_installer_unavailable",
            "device_info_unavailable" ->
                "This device couldn't apply your organisation's settings" to
                    "Try again. If it keeps happening, ask your IT administrator to check this device's Android management setup."
            else -> when {
                code.startsWith("http_") -> describeHttp(code)
                code.startsWith("unknown_setting:") || code.startsWith("invalid_setting_value:") ->
                    "Part of your organisation's policy isn't valid" to
                        "Ask your IT administrator to check the device policy, then try again."
                else ->
                    "Something went wrong" to
                        "Try again. If this keeps happening, ask your IT administrator and share the details below."
            }
        }

        val technical = if (detail.isNullOrBlank()) code else "$code — ${detail.trim()}"
        return UserErrorCopy(
            title = title,
            message = message,
            supportText = "For your IT administrator: $technical",
        )
    }

    private fun describeHttp(code: String): Pair<String, String> {
        val status = code.removePrefix("http_").toIntOrNull()
        return when {
            status == 404 ->
                "We couldn't reach your organisation's Mattrax server" to
                    "Ask your IT administrator to check the enrollment DNS record and server address for your organisation."
            status == 401 || status == 403 ->
                "Your organisation's Mattrax server refused the request" to
                    "Try again, and ask your IT administrator to check that this device is allowed to enroll."
            status == 429 ->
                "Too many attempts" to
                    "Wait a few minutes and try again."
            status != null && status >= 500 ->
                "Your organisation's Mattrax server had a problem" to
                    "Try again shortly. If it keeps happening, ask your IT administrator to check the server."
            else ->
                "Your organisation's Mattrax server returned an error" to
                    "Try again. If it keeps happening, ask your IT administrator with the details below."
        }
    }
}
