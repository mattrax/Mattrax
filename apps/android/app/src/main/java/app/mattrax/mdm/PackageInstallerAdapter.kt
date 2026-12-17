package app.mattrax.mdm

import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.os.Build
import org.json.JSONObject
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import java.util.Base64

/**
 * Self-hosted APK installation through PackageInstaller. The Rust engine passes
 * either a local path or a signed download URL plus checksum. Google Play backed
 * items are routed through the capability-gated Google adapter and fail
 * explicitly when Play Services or the integration is unavailable.
 */
object PackageInstallerAdapter {
    const val ACTION_INSTALL_STATUS = "app.mattrax.mdm.action.INSTALL_STATUS"
    const val EXTRA_PACKAGE_NAME = "app.mattrax.mdm.extra.PACKAGE_NAME"
    private const val MAX_APK_BYTES = 512L * 1024L * 1024L

    fun install(context: Context, json: String): String {
        val request = parseJsonObject(json)
            ?: return errorJson("invalid_request", "request is not valid JSON", unsupported = false)
        val provider = request.optString("provider", "self_hosted_apk").ifBlank { "self_hosted_apk" }
        if (provider == "managed_google_play") {
            return try {
                GoogleAdapter.handle(context, JSONObject(json).put("action", "install").toString())
            } catch (_: Exception) {
                errorJson("managed_google_play_unavailable", "Managed Google Play is not configured", true)
            }
        }
        if (provider != "self_hosted_apk") {
            return errorJson("unsupported_provider", "unsupported package provider", true)
        }
        val role = ManagementRole.resolve(context)
        if (role == ManagementRole.NONE) return errorJson("unsupported_scope", "device has no management role", true)
        val installer = context.getSystemService(PackageInstaller::class.java)
            ?: return errorJson("unsupported_api", "PackageInstaller is unavailable", true)
        val packageName = request.optString("package", "").ifBlank { null }
        if (packageName != null && !DpmPureParsers.validPackageName(packageName)) {
            return errorJson("invalid_value", "invalid package name", false)
        }
        val checksum = request.optString("checksum", "").ifBlank { null }

        var downloaded = false
        val file: File
        val path = firstString(request, "apk_path", "path", "file")
        if (path != null) {
            val canonical = try { File(path).canonicalFile } catch (_: Exception) {
                return errorJson("invalid_request", "apk path is invalid", false)
            }
            if (!isAllowedApkPath(context, canonical)) {
                return errorJson("invalid_request", "apk must be inside app-private storage", false)
            }
            if (!canonical.isFile || canonical.length() <= 0L) {
                return errorJson("file_not_found", "apk file does not exist", false)
            }
            if (!matchesChecksum(canonical, checksum)) {
                return errorJson("checksum_mismatch", "apk checksum did not match", false)
            }
            file = canonical
        } else {
            val url = request.optString("url", "")
            if (url.isBlank()) {
                return errorJson("invalid_request", "self-hosted APK requires a verified URL or apk_path", false)
            }
            val result = downloadApk(context, url, checksum, packageName)
            val downloadedFile = result.file
                ?: return errorJson(
                    result.code ?: "download_failed",
                    result.message ?: "APK download failed",
                    false,
                )
            file = downloadedFile
            downloaded = true
        }

        val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
        params.setSize(file.length())
        if (packageName != null) params.setAppPackageName(packageName)
        try {
            params.setInstallReason(PackageManager.INSTALL_REASON_POLICY)
        } catch (_: Throwable) {
            // Older platform builds may ignore the install reason.
        }
        var userActionRequired = role != ManagementRole.DEVICE_OWNER
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            try {
                params.setRequireUserAction(
                    if (role == ManagementRole.DEVICE_OWNER) PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED
                    else PackageInstaller.SessionParams.USER_ACTION_UNSPECIFIED,
                )
                userActionRequired = role != ManagementRole.DEVICE_OWNER
            } catch (_: Throwable) {
                userActionRequired = true
            }
        }

        var sessionId = -1
        try {
            sessionId = installer.createSession(params)
            val session = installer.openSession(sessionId)
            try {
                file.inputStream().use { input ->
                    session.openWrite("base.apk", 0L, file.length()).use { output ->
                        input.copyTo(output)
                        session.fsync(output)
                    }
                }
                val resultIntent = Intent(context, InstallResultReceiver::class.java).apply {
                    action = ACTION_INSTALL_STATUS
                    putExtra(EXTRA_PACKAGE_NAME, packageName ?: "")
                }
                val flags = PendingIntent.FLAG_UPDATE_CURRENT or
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) PendingIntent.FLAG_MUTABLE else 0
                val pendingIntent = PendingIntent.getBroadcast(context, sessionId, resultIntent, flags)
                session.commit(pendingIntent.intentSender)
            } catch (error: Throwable) {
                try { session.abandon() } catch (_: Throwable) {}
                throw error
            } finally {
                session.close()
            }
        } catch (error: Throwable) {
            if (sessionId >= 0) {
                try { installer.abandonSession(sessionId) } catch (_: Throwable) {}
            }
            if (downloaded) file.delete()
            return errorJson("install_failed", error.message ?: "PackageInstaller session failed", false)
        }
        if (downloaded) file.delete()

        return JSONObject()
            .put("ok", true)
            .put("session_id", sessionId)
            .put("package", packageName ?: JSONObject.NULL)
            .put("provider", provider)
            .put("user_action_required", userActionRequired)
            .toString()
    }

    private data class DownloadResult(val file: File? = null, val code: String? = null, val message: String? = null)

    private fun downloadApk(
        context: Context,
        urlText: String,
        checksum: String?,
        packageName: String?,
    ): DownloadResult {
        if (!android.net.Uri.parse(urlText).scheme.equals("https", ignoreCase = true)) {
            return DownloadResult(code = "invalid_request", message = "APK URL must use https")
        }
        val directory = File(context.cacheDir, "apk_downloads")
        if (!directory.exists() && !directory.mkdirs()) {
            return DownloadResult(code = "download_failed", message = "could not create download directory")
        }
        val stem = (packageName ?: "package").replace(Regex("[^A-Za-z0-9._-]"), "_")
        val destination = File(directory, stem + "-" + System.nanoTime() + ".apk")
        val temporary = File(directory, destination.name + ".part")
        fun failed(code: String, message: String): DownloadResult {
            temporary.delete()
            return DownloadResult(code = code, message = message)
        }
        var connection: HttpURLConnection? = null
        return try {
            val opened = URL(urlText).openConnection() as? HttpURLConnection
                ?: return failed("download_failed", "unsupported download connection")
            connection = opened
            opened.connectTimeout = 15_000
            opened.readTimeout = 30_000
            opened.instanceFollowRedirects = true
            opened.useCaches = false
            opened.requestMethod = "GET"
            val status = opened.responseCode
            if (status !in 200..299) return failed("download_failed", "download returned HTTP " + status)
            val digest = MessageDigest.getInstance("SHA-256")
            var total = 0L
            opened.inputStream.use { input ->
                temporary.outputStream().use { output ->
                    val buffer = ByteArray(16 * 1024)
                    while (true) {
                        val read = input.read(buffer)
                        if (read < 0) break
                        total += read
                        if (total > MAX_APK_BYTES) return failed("download_too_large", "APK exceeds size limit")
                        output.write(buffer, 0, read)
                        digest.update(buffer, 0, read)
                    }
                }
            }
            if (total <= 0L) return failed("download_failed", "downloaded APK was empty")
            if (!checksum.isNullOrBlank() && !checksumMatches(checksum, digest.digest().toHex())) {
                return failed("checksum_mismatch", "apk checksum did not match")
            }
            if (!temporary.renameTo(destination)) {
                temporary.copyTo(destination, overwrite = true)
                temporary.delete()
            }
            DownloadResult(file = destination)
        } catch (_: Exception) {
            failed("download_failed", "APK download failed")
        } finally {
            try { connection?.disconnect() } catch (_: Throwable) {}
        }
    }

    private fun matchesChecksum(file: File, checksum: String?): Boolean {
        if (checksum.isNullOrBlank()) return true
        return try {
            val digest = MessageDigest.getInstance("SHA-256")
            file.inputStream().use { input ->
                val buffer = ByteArray(16 * 1024)
                while (true) {
                    val read = input.read(buffer)
                    if (read < 0) break
                    digest.update(buffer, 0, read)
                }
            }
            checksumMatches(checksum, digest.digest().toHex())
        } catch (_: Exception) {
            false
        }
    }

    private fun checksumMatches(expected: String, actualHex: String): Boolean {
        val normalized = expected.trim().removePrefix("sha256:").removePrefix("SHA256:")
        if (normalized.equals(actualHex, ignoreCase = true)) return true
        return try {
            Base64.getDecoder().decode(normalized).toHex().equals(actualHex, ignoreCase = true)
        } catch (_: Exception) {
            false
        }
    }

    private fun ByteArray.toHex(): String {
        val builder = StringBuilder(size * 2)
        for (byte in this) {
            builder.append(HEX[(byte.toInt() shr 4) and 0x0f])
            builder.append(HEX[byte.toInt() and 0x0f])
        }
        return builder.toString()
    }

    private val HEX = "0123456789abcdef".toCharArray()

    private fun isAllowedApkPath(context: Context, file: File): Boolean {
        val roots = listOfNotNull(
            context.filesDir,
            context.cacheDir,
            context.noBackupFilesDir,
            context.getExternalFilesDir(null),
        ).mapNotNull { try { it.canonicalFile } catch (_: Exception) { null } }
        return roots.any { file.path == it.path || file.path.startsWith(it.path + File.separator) }
    }
}
