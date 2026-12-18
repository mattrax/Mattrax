@file:Suppress("DEPRECATION")
package app.mattrax.android
import android.Manifest
import android.app.Application
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.app.admin.*
import android.app.admin.DeviceAdminReceiver
import android.app.admin.DevicePolicyManager
import android.content.*
import android.content.ActivityNotFoundException
import android.content.BroadcastReceiver
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.graphics.Bitmap
import android.net.*
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.ProxyInfo
import android.net.Uri
import android.net.wifi.*
import android.os.*
import android.os.Build
import android.os.Bundle
import android.os.IBinder
import android.provider.Settings
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyInfo
import android.security.keystore.KeyProperties
import android.security.keystore.StrongBoxUnavailableException
import android.webkit.WebResourceRequest
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.browser.customtabs.CustomTabsIntent
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.viewModelScope
import androidx.work.*
import app.mattrax.android.EnrollUriSummary.Kind
import java.io.ByteArrayOutputStream
import java.io.File
import java.net.HttpURLConnection
import java.net.IDN
import java.net.InetAddress
import java.net.URL
import java.nio.ByteBuffer
import java.nio.charset.CodingErrorAction
import java.nio.charset.StandardCharsets
import java.security.Key
import java.security.KeyFactory
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.MessageDigest
import java.security.PrivateKey
import java.security.PublicKey
import java.security.Signature
import java.security.spec.ECGenParameterSpec
import java.time.Duration
import java.time.Instant
import java.time.MonthDay
import java.time.OffsetDateTime
import java.util.Base64
import java.util.concurrent.CompletableFuture
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.json.*
import org.json.JSONArray
import org.json.JSONObject
object KeystoreAdapter {
    private const val ANDROID_KEYSTORE = "AndroidKeyStore"
    private const val META_PREFS = "keystore_meta"
    private const val KEY_PUBLIC_PREFIX = "public:"
    private const val KEY_BACKING_PREFIX = "backing:"
    private val ALIAS_PATTERN = Regex("[A-Za-z0-9._:-]{1,256}")
    private val SIGNATURE_ALGORITHMS = setOf("SHA256withECDSA", "SHA384withECDSA", "SHA512withECDSA")
    data class GeneratedKey(val publicKeyDerB64: String, val backing: String)
    fun generate(context: Context, alias: String, preferStrongBox: Boolean): GeneratedKey {
        validateAlias(alias); deleteAliasInternal(alias)
        var lastError: Throwable? = null; var strongBox = preferStrongBox
        val generated = try {
            if (preferStrongBox) {
                try { generateKeyPair(alias, true) } catch (error: Throwable) {
                    lastError = error; strongBox = false; deleteAliasInternal(alias); generateKeyPair(alias, false)
                }
            } else generateKeyPair(alias, false)
        } catch (error: Throwable) { deleteAliasInternal(alias); throw IllegalStateException("keystore key generation failed", lastError ?: error) }
        val publicKey = loadKeyStore().getCertificate(alias)?.publicKey ?: generated
        val publicB64 = Base64.getEncoder().encodeToString(publicKey.encoded)
        val backing = detectBackingForAlias(alias, strongBox)
        prefs(context).edit().putString(KEY_PUBLIC_PREFIX + alias, publicB64).putString(KEY_BACKING_PREFIX + alias, backing).apply()
        return GeneratedKey(publicB64, backing)
    }
    fun sign(alias: String, dataB64: String, algorithm: String): String {
        validateAlias(alias)
        if (algorithm !in SIGNATURE_ALGORITHMS) throw IllegalArgumentException("unsupported signature algorithm")
        val data = try { Base64.getDecoder().decode(dataB64) } catch (_: IllegalArgumentException) { throw IllegalArgumentException("invalid base64 data") }
        val key = loadKeyStore().getKey(alias, null) as? PrivateKey ?: throw IllegalStateException("keystore key not found")
        return Signature.getInstance(algorithm).run { initSign(key); update(data); Base64.getEncoder().encodeToString(sign()) }
    }
    fun publicKey(context: Context, alias: String): String {
        validateAlias(alias)
        val encoded = loadKeyStore().getCertificate(alias)?.publicKey?.encoded ?: prefs(context).getString(KEY_PUBLIC_PREFIX + alias, null)?.let { Base64.getDecoder().decode(it) } ?: throw IllegalStateException("keystore key not found")
        return Base64.getEncoder().encodeToString(encoded)
    }
    fun backing(context: Context, alias: String): String {
        validateAlias(alias)
        val key = loadKeyStore().getKey(alias, null) ?: throw IllegalStateException("keystore key not found")
        return detectBacking(key, prefs(context).getString(KEY_BACKING_PREFIX + alias, null) == "strongbox")
    }
    fun delete(context: Context, alias: String) {
        validateAlias(alias); deleteAliasInternal(alias)
        prefs(context).edit().remove(KEY_PUBLIC_PREFIX + alias).remove(KEY_BACKING_PREFIX + alias).apply()
    }
    fun currentBackingOrNull(): String? = try {
        val keyStore = loadKeyStore(); val aliases = keyStore.aliases().toList()
        val alias = aliases.firstOrNull { it.startsWith("dev-key") } ?: aliases.firstOrNull() ?: return null
        keyStore.getKey(alias, null)?.let { detectBacking(it, false) }
    } catch (_: Throwable) { null }
    private fun generateKeyPair(alias: String, strongBox: Boolean): PublicKey {
        val builder = KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_SIGN or KeyProperties.PURPOSE_VERIFY).setAlgorithmParameterSpec(ECGenParameterSpec("secp256r1")).setDigests(KeyProperties.DIGEST_SHA256, KeyProperties.DIGEST_SHA384, KeyProperties.DIGEST_SHA512)
            .setUserAuthenticationRequired(false)
        try { builder.setIsStrongBoxBacked(strongBox) } catch (error: StrongBoxUnavailableException) { if (strongBox) throw error }
        return KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_EC, ANDROID_KEYSTORE).apply { initialize(builder.build()) }.generateKeyPair().public
    }
    private fun detectBackingForAlias(alias: String, requestedStrongBox: Boolean): String = loadKeyStore().getKey(alias, null)?.let { detectBacking(it, requestedStrongBox) } ?: if (requestedStrongBox) "strongbox" else "software"
    @Suppress("DEPRECATION")
    private fun detectBacking(key: Key, requestedStrongBox: Boolean): String {
        val info = try { KeyFactory.getInstance(key.algorithm, ANDROID_KEYSTORE).getKeySpec(key, KeyInfo::class.java) }
        catch (_: Throwable) { return if (requestedStrongBox) "strongbox" else "software" }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) return when (info.securityLevel) {
            KeyProperties.SECURITY_LEVEL_STRONGBOX -> "strongbox"; KeyProperties.SECURITY_LEVEL_TRUSTED_ENVIRONMENT -> "tee"; else -> "software"
        }
        return when { requestedStrongBox -> "strongbox"; info.isInsideSecureHardware -> "tee"; else -> "software" }
    }
    private fun prefs(context: Context) = context.getSharedPreferences(META_PREFS, Context.MODE_PRIVATE)
    private fun loadKeyStore(): KeyStore = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
    private fun deleteAliasInternal(alias: String) {
        try { val keyStore = loadKeyStore(); if (keyStore.containsAlias(alias)) keyStore.deleteEntry(alias) } catch (_: Throwable) {}
    }
    private fun validateAlias(alias: String) { if (!ALIAS_PATTERN.matches(alias)) throw IllegalArgumentException("invalid keystore alias") }
}
object PackageInstallerAdapter {
    const val ACTION_INSTALL_STATUS = "app.mattrax.android.action.INSTALL_STATUS"
    const val EXTRA_PACKAGE_NAME = "app.mattrax.android.extra.PACKAGE_NAME"
    private const val MAX_APK_BYTES = 512L * 1024L * 1024L
    private val HEX = "0123456789abcdef".toCharArray()
    private class DownloadFailure(val code: String, val detail: String) : Exception(detail)
    fun install(context: Context, json: String): String {
        val request = parseJsonObject(json) ?: return errorJson("invalid_request", "request is not valid JSON", unsupported = false)
        val provider = request.optString("provider", "self_hosted_apk").ifBlank { "self_hosted_apk" }
        if (provider == "managed_google_play") {
            return try { GoogleAdapter.handle(context, request.put("action", "install").toString()) }
            catch (_: Exception) { errorJson("managed_google_play_unavailable", "Managed Google Play is not configured", true) }
        }
        if (provider != "self_hosted_apk") return errorJson("unsupported_provider", "unsupported package provider", true)
        val role = ManagementRole.resolve(context)
        if (role == ManagementRole.NONE) return errorJson("unsupported_scope", "device has no management role", true)
        val installer = context.getSystemService(PackageInstaller::class.java) ?: return errorJson("unsupported_api", "PackageInstaller is unavailable", true)
        val packageName = request.optString("package", "").ifBlank { null }
        if (packageName != null && !DpmPureParsers.validPackageName(packageName)) return errorJson("invalid_value", "invalid package name", false)
        val checksum = request.optString("checksum", "").ifBlank { null }
        var downloaded = false
        val file: File
        val path = firstString(request, "apk_path", "path", "file")
        if (path != null) {
            val canonical = try { File(path).canonicalFile } catch (_: Exception) { return errorJson("invalid_request", "apk path is invalid", false) }
            if (!isAllowedApkPath(context, canonical)) return errorJson("invalid_request", "apk must be inside app-private storage", false)
            if (!canonical.isFile || canonical.length() <= 0L) return errorJson("file_not_found", "apk file does not exist", false)
            if (!matchesChecksum(canonical, checksum)) return errorJson("checksum_mismatch", "apk checksum did not match", false)
            file = canonical
        } else {
            val url = request.optString("url", "")
            if (url.isBlank()) return errorJson("invalid_request", "self-hosted APK requires a verified URL or apk_path", false)
            file = try { downloadApk(context, url, checksum, packageName) } catch (failure: DownloadFailure) { return errorJson(failure.code, failure.detail, false) }
            downloaded = true
        }
        val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
        params.setSize(file.length()); if (packageName != null) params.setAppPackageName(packageName)
        runCatching { params.setInstallReason(PackageManager.INSTALL_REASON_POLICY) }
        var userActionRequired = role != ManagementRole.DEVICE_OWNER
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            try { params.setRequireUserAction(if (userActionRequired) PackageInstaller.SessionParams.USER_ACTION_UNSPECIFIED else PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED) }
            catch (_: Throwable) { userActionRequired = true }
        }
        var sessionId = -1
        try {
            sessionId = installer.createSession(params)
            installer.openSession(sessionId).apply {
                try {
                    file.inputStream().use { input -> openWrite("base.apk", 0L, file.length()).use { output -> input.copyTo(output); fsync(output) } }
                    val resultIntent = Intent(context, InstallResultReceiver::class.java).apply {
                        action = ACTION_INSTALL_STATUS; putExtra(EXTRA_PACKAGE_NAME, packageName ?: "")
                    }
                    val flags = PendingIntent.FLAG_UPDATE_CURRENT or if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) PendingIntent.FLAG_MUTABLE else 0
                    commit(PendingIntent.getBroadcast(context, sessionId, resultIntent, flags).intentSender)
                } catch (error: Throwable) {
                    try { abandon() } catch (_: Throwable) {}
                    throw error
                } finally { close() }
            }
        } catch (error: Throwable) {
            if (sessionId >= 0) try { installer.abandonSession(sessionId) } catch (_: Throwable) {}
            return errorJson("install_failed", error.message ?: "PackageInstaller session failed", false)
        } finally { if (downloaded) file.delete() }
        return JSONObject().put("ok", true).put("session_id", sessionId).put("package", packageName ?: JSONObject.NULL).put("provider", provider).put("user_action_required", userActionRequired).toString()
    }
    private fun downloadApk(context: Context, urlText: String, checksum: String?, packageName: String?): File {
        if (!Uri.parse(urlText).scheme.equals("https", ignoreCase = true)) throw DownloadFailure("invalid_request", "APK URL must use https")
        val directory = File(context.cacheDir, "apk_downloads")
        if (!directory.exists() && !directory.mkdirs()) throw DownloadFailure("download_failed", "could not create download directory")
        val stem = (packageName ?: "package").replace(Regex("[^A-Za-z0-9._-]"), "_")
        val destination = File(directory, stem + "-" + System.nanoTime() + ".apk"); val temporary = File(directory, destination.name + ".part")
        fun failed(code: String, message: String): Nothing { temporary.delete(); throw DownloadFailure(code, message) }
        var connection: HttpURLConnection? = null
        return try {
            val opened = URL(urlText).openConnection() as? HttpURLConnection ?: failed("download_failed", "unsupported download connection")
            connection = opened
            opened.apply { connectTimeout = 15_000; readTimeout = 30_000; instanceFollowRedirects = true; useCaches = false; requestMethod = "GET" }
            val status = opened.responseCode
            if (status !in 200..299) failed("download_failed", "download returned HTTP " + status)
            val digest = MessageDigest.getInstance("SHA-256"); var total = 0L
            opened.inputStream.use { input -> temporary.outputStream().use { output ->
                    val buffer = ByteArray(16 * 1024)
                    while (true) {
                        val read = input.read(buffer)
                        if (read < 0) break
                        total += read
                        if (total > MAX_APK_BYTES) failed("download_too_large", "APK exceeds size limit")
                        output.write(buffer, 0, read); digest.update(buffer, 0, read)
                    }
                }
            }
            if (total <= 0L) failed("download_failed", "downloaded APK was empty")
            if (!checksum.isNullOrBlank() && !checksumMatches(checksum, digest.digest().toHex())) failed("checksum_mismatch", "apk checksum did not match")
            if (!temporary.renameTo(destination)) { temporary.copyTo(destination, overwrite = true); temporary.delete() }
            destination
        } catch (failure: DownloadFailure) { throw failure
        } catch (_: Exception) { failed("download_failed", "APK download failed")
        } finally { try { connection?.disconnect() } catch (_: Throwable) {} }
    }
    private fun matchesChecksum(file: File, checksum: String?): Boolean {
        if (checksum.isNullOrBlank()) return true
        return try {
            val digest = MessageDigest.getInstance("SHA-256")
            file.inputStream().use { input ->
                val buffer = ByteArray(16 * 1024)
                while (true) { val read = input.read(buffer); if (read < 0) break; digest.update(buffer, 0, read) }
            }
            checksumMatches(checksum, digest.digest().toHex())
        } catch (_: Exception) { false }
    }
    private fun checksumMatches(expected: String, actualHex: String): Boolean {
        val normalized = expected.trim().removePrefix("sha256:").removePrefix("SHA256:")
        if (normalized.equals(actualHex, ignoreCase = true)) return true
        return try { Base64.getDecoder().decode(normalized).toHex().equals(actualHex, ignoreCase = true) } catch (_: Exception) { false }
    }
    private fun ByteArray.toHex(): String = buildString(size * 2) {
        for (byte in this@toHex) { append(HEX[(byte.toInt() shr 4) and 0x0f]); append(HEX[byte.toInt() and 0x0f]) }
    }
    private fun isAllowedApkPath(context: Context, file: File): Boolean {
        val roots = listOf(context.filesDir, context.cacheDir, context.noBackupFilesDir, context.getExternalFilesDir(null)).filterNotNull()
        return roots.any { root ->
            val canonical = try { root.canonicalFile } catch (_: Exception) { return@any false }
            file.path == canonical.path || file.path.startsWith(canonical.path + File.separator)
        }
    }
}
object ProvisioningAdapter {
    fun startProvisioning(context: Context, json: String): String {
        val request = parseJsonObject(json) ?: return unsupported("invalid_request")
        val role = ManagementRole.resolve(context)
        if (role != ManagementRole.NONE) return resultJson(true, "already_provisioned" to true, "mode" to role)
        val action = request.optString("action", "")
        val mode = request.optString("mode", request.optString("provisioning_mode", "")).ifBlank {
            if (action == "work_profile" || action == "device_owner") action else return unsupported("mode_required")
        }
        if (mode == "device_owner") return unsupported("device_owner_requires_provisioning")
        if (mode != "work_profile") return unsupported("unknown_mode")
        val dpm = context.getSystemService(DevicePolicyManager::class.java) ?: return unsupported("provisioning_unavailable")
        val allowed = try { dpm.isProvisioningAllowed(DevicePolicyManager.ACTION_PROVISION_MANAGED_PROFILE) } catch (_: Throwable) { false }
        if (!allowed) return unsupported("provisioning_not_allowed")
        val admin = ComponentName(context, MdmDeviceAdminReceiver::class.java)
        val intent = Intent(DevicePolicyManager.ACTION_PROVISION_MANAGED_PROFILE).apply {
            putExtra(DevicePolicyManager.EXTRA_PROVISIONING_DEVICE_ADMIN_COMPONENT_NAME, admin)
            val values = ProvisioningExtras.extract(mapOf("server" to firstString(request, "server", "server_url"), "token" to firstString(request, "token"), "ca" to firstString(request, "ca", "ca_pin"), "mode" to mode,))
            if (values.isNotEmpty()) {
                val extras = Bundle()
                for ((key, value) in values) extras.putString(key, value)
                putExtra(DevicePolicyManager.EXTRA_PROVISIONING_ADMIN_EXTRAS_BUNDLE, extras)
            }
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        return try {
            context.startActivity(intent)
            resultJson(true, "mode" to "work_profile", "launched" to true)
        } catch (_: ActivityNotFoundException) { unsupported("provisioning_activity_unavailable") }
        catch (_: SecurityException) { unsupported("provisioning_not_allowed") }
        catch (_: Throwable) { unsupported("provisioning_launch_failed") }
    }
    private fun unsupported(reason: String): String = resultJson(false, "unsupported" to true, "reason" to reason)
}
object PlatformBridge {
    @JvmStatic fun keystoreGenerate(alias: String, preferStrongBox: Boolean): String {
        val generated = KeystoreAdapter.generate(AppContext.require(), alias, preferStrongBox)
        return JSONObject().put("public_key_der_b64", generated.publicKeyDerB64).put("backing", generated.backing).toString()
    }
    @JvmStatic fun keystoreSign(alias: String, dataB64: String, algorithm: String): String = KeystoreAdapter.sign(alias, dataB64, algorithm)
    @JvmStatic fun keystorePublicKey(alias: String): String = KeystoreAdapter.publicKey(AppContext.require(), alias)
    @JvmStatic fun keystoreBacking(alias: String): String = KeystoreAdapter.backing(AppContext.require(), alias)
    @JvmStatic fun keystoreDelete(alias: String) = KeystoreAdapter.delete(AppContext.require(), alias)
    @JvmStatic fun managementRole(): String = ManagementRole.resolve(AppContext.require())
    @JvmStatic fun deviceInfo(): String {
        val context = AppContext.require(); val packageManager = context.packageManager; val capabilities = JSONArray()
        if (isPackageInstalled(packageManager, "com.google.android.gms")) capabilities.put("play_services")
        if (isPackageInstalled(packageManager, "com.android.vending")) capabilities.put("play_store")
        if (hasStrongBox(packageManager)) capabilities.put("strongbox")
        if (context.getSystemService(PackageInstaller::class.java) != null) capabilities.put("package_installer")
        return JSONObject().put("sdk_int", Build.VERSION.SDK_INT).put("os_version", Build.VERSION.RELEASE).put("manufacturer", Build.MANUFACTURER).put("model", Build.MODEL).put("management_mode", managementRole()).put("capabilities", capabilities)
            .put("key_backing", KeystoreAdapter.currentBackingOrNull() ?: "software").toString()
    }
    private inline fun wrapped(message: String, block: () -> String): String = try { block() } catch (_: Throwable) { errorJson("internal_error", message) }
    @JvmStatic fun dpmApply(commandJson: String): String = wrapped("DPM apply failed") { DpmAdapter.apply(commandJson) }
    @JvmStatic fun dpmRelease(commandJson: String): String = wrapped("DPM release failed") { DpmAdapter.release(commandJson) }
    @JvmStatic fun deviceReboot(): String = wrapped("device reboot failed") { DpmAdapter.reboot() }
    @JvmStatic fun deviceLock(): String = wrapped("device lock failed") { DpmAdapter.lock() }
    @JvmStatic fun deviceWipe(): String = wrapped("device wipe failed") { DpmAdapter.wipe() }
    @JvmStatic fun schedule(workJson: String) = ignore { ScheduleAdapter.schedule(AppContext.require(), workJson) }
    @JvmStatic fun notify(notificationJson: String) = ignore { NotificationAdapter.notifyFromJson(AppContext.require(), notificationJson) }
    @JvmStatic fun dnsLookup(name: String): String = NetworkAdapter.dnsLookup(AppContext.require(), name)
    @JvmStatic fun networkState(): String = NetworkAdapter.networkState(AppContext.require())
    @JvmStatic fun startProvisioning(json: String): String = ProvisioningAdapter.startProvisioning(AppContext.require(), json)
    @JvmStatic fun googleAdapter(json: String): String = GoogleAdapter.handle(AppContext.require(), json)
    @JvmStatic fun installPackage(json: String): String = PackageInstallerAdapter.install(AppContext.require(), json)
    private inline fun ignore(block: () -> Unit) { try { block() } catch (_: Throwable) {} }
    internal fun isPackageInstalled(packageManager: PackageManager, packageName: String): Boolean = try { packageManager.getPackageInfo(packageName, 0); true } catch (_: PackageManager.NameNotFoundException) { false }
    internal fun hasStrongBox(packageManager: PackageManager): Boolean = packageManager.hasSystemFeature(PackageManager.FEATURE_STRONGBOX_KEYSTORE)
}
object NotificationAdapter {
    const val CHANNEL_SERVICE = "mattrax_service"
    const val CHANNEL_NOTIFY = "mattrax_notifications"
    fun canPostNotifications(context: Context): Boolean = Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU || context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED
    fun ensureChannels(context: Context) {
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        manager.createNotificationChannel(NotificationChannel(CHANNEL_SERVICE, "Mattrax background management", NotificationManager.IMPORTANCE_LOW).apply {
            description = "Keeps Mattrax connected while this device is managed."; setShowBadge(false)
        })
        manager.createNotificationChannel(NotificationChannel(CHANNEL_NOTIFY, "Mattrax notifications", NotificationManager.IMPORTANCE_DEFAULT).apply {
            description = "Notifications from your device administrator."
        })
    }
    fun buildServiceNotification(context: Context): Notification {
        ensureChannels(context)
        return Notification.Builder(context, CHANNEL_SERVICE).setSmallIcon(R.drawable.ic_stat_mattrax).setContentTitle("Mattrax").setContentText("Managing this device").setOngoing(true).setOnlyAlertOnce(true).setShowWhen(false).setCategory(Notification.CATEGORY_SERVICE)
            .setContentIntent(openAppIntent(context)).build()
    }
    fun notifyFromJson(context: Context, json: String) {
        val obj = parseJsonObject(json) ?: return
        ensureChannels(context)
        val id = obj.optString("id", "mattrax").ifBlank { "mattrax" }; val text = obj.optString("text", ""); val ongoing = obj.optBoolean("ongoing", false)
        val builder = Notification.Builder(context, CHANNEL_NOTIFY).setSmallIcon(R.drawable.ic_stat_mattrax).setContentTitle(obj.optString("title", "Mattrax")).setContentText(text).setOngoing(ongoing).setAutoCancel(!ongoing).setContentIntent(openAppIntent(context))
        if (text.length > 80) builder.setStyle(Notification.BigTextStyle().bigText(text))
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        manager.notify(id.hashCode(), builder.build())
    }
    private fun openAppIntent(context: Context): PendingIntent {
        val intent = Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
        return PendingIntent.getActivity(context, 0, intent, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
    }
}
object NetworkAdapter {
    private val HOSTNAME_PATTERN = Regex("^[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?(?:\\.[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?)*$")
    fun networkState(context: Context): String {
        val (online, metered) = try {
            val manager = context.getSystemService(ConnectivityManager::class.java)
            val caps = manager?.activeNetwork?.let { manager.getNetworkCapabilities(it) }
            val online = caps?.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET) == true && caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_SUSPENDED)
            online to (caps != null && !caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED))
        } catch (_: Throwable) { false to false }
        return JSONObject().put("online", online).put("metered", metered).toString()
    }
    fun dnsLookup(context: Context, rawName: String): String {
        val records = try { lookup(context, rawName) } catch (_: Throwable) { emptyList() }
        return JSONObject().put("records", JSONArray(records)).toString()
    }
    private fun lookup(context: Context, rawName: String): List<String> {
        val name = normalizeName(rawName) ?: return emptyList()
        val network = context.getSystemService(ConnectivityManager::class.java)?.activeNetwork
        val cnames = queryCnames(network, name)
        if (cnames.isNotEmpty()) return cnames
        val addresses = try { network?.getAllByName(name) ?: InetAddress.getAllByName(name) } catch (_: Throwable) { emptyArray() }
        return addresses.mapNotNull { it.hostAddress }.distinct()
    }
    private fun normalizeName(rawName: String): String? {
        val trimmed = rawName.trim().trimEnd('.')
        if (trimmed.isEmpty() || trimmed.length > 253) return null
        return try { IDN.toASCII(trimmed).lowercase().takeIf { HOSTNAME_PATTERN.matches(it) } } catch (_: Exception) { null }
    }
    private fun queryCnames(network: Network?, name: String): List<String> {
        val executor = Executors.newSingleThreadExecutor(); val result = CompletableFuture<ByteArray?>()
        return try {
            DnsResolver.getInstance().rawQuery(network, name, DnsResolver.CLASS_IN, 5, DnsResolver.FLAG_EMPTY, executor, null,
                object : DnsResolver.Callback<ByteArray> {
                    override fun onAnswer(answer: ByteArray, code: Int) { result.complete(if (code == 0) answer else null) }
                    override fun onError(error: DnsResolver.DnsException) { result.complete(null) }
                },)
            result.get(5, TimeUnit.SECONDS)?.let(DnsMessage::parseCnameTargets) ?: emptyList()
        } catch (_: Throwable) { emptyList() } finally { executor.shutdownNow() }
    }
}
object ScheduleAdapter {
    private const val UNIQUE_PERIODIC_SYNC = "mattrax-periodic-sync"
    private const val UNIQUE_CERTIFICATE_TICK = "mattrax-certificate-tick"
    fun schedule(context: Context, workJson: String) {
        val request = parseJsonObject(workJson) ?: return
        when (request.optString("kind", "")) {
            "periodic_sync" -> schedulePeriodicSync(context, request.optLong("interval_minutes", 60L))
            "certificate_renewal" -> request.optString("at", "").takeIf { it.isNotBlank() }?.let { scheduleCertificateTick(context, it) }
        }
    }
    fun schedulePeriodicSync(context: Context, intervalMinutes: Long) = enqueuePeriodicSync(context, intervalMinutes.coerceAtLeast(15L), ExistingPeriodicWorkPolicy.UPDATE)
    fun ensureDefaultPeriodicSync(context: Context) = enqueuePeriodicSync(context, 60L, ExistingPeriodicWorkPolicy.KEEP)
    private fun enqueuePeriodicSync(context: Context, minutes: Long, policy: ExistingPeriodicWorkPolicy) {
        try {
            val request = PeriodicWorkRequest.Builder(PeriodicSyncWorker::class.java, minutes, TimeUnit.MINUTES).build()
            WorkManager.getInstance(context.applicationContext).enqueueUniquePeriodicWork(UNIQUE_PERIODIC_SYNC, policy, request)
        } catch (_: Throwable) {
        }
    }
    private fun scheduleCertificateTick(context: Context, at: String) {
        val instant = runCatching { Instant.parse(at) }.getOrNull() ?: runCatching { OffsetDateTime.parse(at).toInstant() }.getOrNull() ?: return
        val delay = Duration.between(Instant.now(), instant).toMillis().coerceAtLeast(0L)
        try {
            val request = OneTimeWorkRequest.Builder(CertificateTickWorker::class.java).setInitialDelay(delay, TimeUnit.MILLISECONDS).build()
            WorkManager.getInstance(context.applicationContext).enqueueUniqueWork(UNIQUE_CERTIFICATE_TICK, ExistingWorkPolicy.REPLACE, request)
        } catch (_: Throwable) {
        }
    }
}
class PeriodicSyncWorker(context: Context, params: WorkerParameters) : Worker(context, params) {
    override fun doWork(): Result = tick(applicationContext, "periodic_tick")
}
class CertificateTickWorker(context: Context, params: WorkerParameters) : Worker(context, params) {
    override fun doWork(): Result = tick(applicationContext, "certificate_tick")
}
private fun tick(app: Context, kind: String): ListenableWorker.Result {
    MdmService.start(app); EngineHost.onEvent(app, kind)
    return ListenableWorker.Result.success()
}
object GoogleAdapter {
    fun handle(context: Context, json: String): String {
        val request = parseJsonObject(json) ?: return errorJson("invalid_request", "request is not valid JSON")
        val packageManager = context.packageManager
        if (!PlatformBridge.isPackageInstalled(packageManager, "com.google.android.gms")) {
            return errorJson("play_services_missing", "Google Play Services is not installed on this device; deploy a self-hosted APK instead")
        }
        val action = request.optString("action", "")
        if ((action == "install" || action == "install_app") && !PlatformBridge.isPackageInstalled(packageManager, "com.android.vending")) {
            return errorJson("play_store_missing", "Google Play Store is not installed on this device")
        }
        val config = request.optJSONObject("config")
        val enabled = request.optBoolean("enabled", false) || request.optBoolean("adapter_enabled", false) || request.optBoolean("configured", false) || config?.optBoolean("enabled", false) == true || config?.optBoolean("configured", false) == true
        if (!enabled) return errorJson("managed_google_play_unavailable", "Managed Google Play integration is not configured and enabled")
        val backend = try { Class.forName("app.mattrax.android.google.PlayEmmBackend") } catch (_: Throwable) { null } ?: return errorJson("unsupported_api", "Google EMM backend is not packaged in this build")
        return try {
            val method = backend.getMethod("handle", Context::class.java, String::class.java)
            method.invoke(null, context, json) as? String ?: errorJson("unsupported_api", "Google adapter returned no result")
        } catch (_: Throwable) { errorJson("unsupported_api", "Google adapter failed") }
    }
}
internal fun parseJsonObject(raw: String): JSONObject? = try { JSONObject(raw) } catch (_: Exception) { null }
internal fun firstString(obj: JSONObject, vararg keys: String): String? = keys.firstNotNullOfOrNull { key -> obj.optString(key, "").takeIf { it.isNotBlank() } }
internal fun errorJson(code: String, message: String, unsupported: Boolean? = null): String = JSONObject().put("ok", false).apply { if (unsupported != null) put("unsupported", unsupported) }.put("code", code).put("message", message).toString()
internal fun resultJson(ok: Boolean, vararg values: Pair<String, Any?>): String = JSONObject().put("ok", ok).apply { for ((key, value) in values) put(key, value) }.toString()
object ManagementRole {
    const val DEVICE_OWNER = "device_owner"
    const val WORK_PROFILE = "work_profile"
    const val NONE = "none"
    fun resolve(context: Context): String = try {
        val dpm = context.getSystemService(DevicePolicyManager::class.java) ?: return NONE
        when {
            dpm.isDeviceOwnerApp(context.packageName) -> DEVICE_OWNER
            dpm.isProfileOwnerApp(context.packageName) -> WORK_PROFILE
            else -> NONE
        }
    } catch (_: Throwable) { NONE }
}
class EffectLedger(context: Context) {
    private val prefs = context.applicationContext.getSharedPreferences("dpm_effect_ledger", Context.MODE_PRIVATE)
    fun get(key: String): String? = prefs.getString(key, null)
    fun set(key: String, value: String?) { prefs.edit().apply { if (value == null) remove(key) else putString(key, value) }.apply() }
    companion object { fun key(scope: String, setting: String): String = "$scope:$setting" }
}
object DpmAdapter {
    private val DEVICE_OWNER_SETTINGS = setOf("statusBarDisabled", "bluetoothDisabled", "connectivity.bluetoothDisabled", "wifiDisabled", "connectivity.wifiDisabled", "tetheringDisabled", "workProfile.crossProfileDataSharingDisabled",
        "updates.freezePeriods", "updates.installWindow", "kiosk.allowedPackages", "kiosk.lockTask", "vpn.alwaysOn", "delegatedGrants")
    private val PROFILE_OWNER_SETTINGS = setOf("workProfile.passwordQuality", "workProfile.passwordExpirationTimeout", "workProfile.maximumFailedPasswordsForWipe")
    fun apply(commandJson: String): String = handle(commandJson, release = false)
    fun release(commandJson: String): String = handle(commandJson, release = true)
    fun reboot(): String = deviceAction { role, dpm, admin -> if (role != ManagementRole.DEVICE_OWNER) err("unsupported_scope", "reboot requires device owner") else { dpm.reboot(admin); ok() }
    }
    fun lock(): String = deviceAction { role, dpm, _ -> if (role == ManagementRole.NONE) err("unsupported_scope", "device has no device owner or profile owner role") else { dpm.lockNow(); ok() }
    }
    fun wipe(): String = deviceAction { role, dpm, _ -> when {
            role == ManagementRole.NONE -> err("unsupported_scope", "device has no device owner or profile owner role")
            role == ManagementRole.DEVICE_OWNER && Build.VERSION.SDK_INT >= 34 -> { dpm.wipeDevice(0); ok() }
            else -> { dpm.wipeData(0); ok() }
        }
    }
    private inline fun deviceAction(block: (String, DevicePolicyManager, ComponentName) -> String): String = try {
        val context = AppContext.require(); val role = ManagementRole.resolve(context)
        val dpm = context.getSystemService(DevicePolicyManager::class.java) ?: return err("unsupported_api", "DevicePolicyManager unavailable")
        block(role, dpm, ComponentName(context, MdmDeviceAdminReceiver::class.java))
    } catch (e: SecurityException) { err("unsupported_scope", e.message ?: "permission denied by DevicePolicyManager") }
    catch (e: Throwable) { err("operation_failed", e.message ?: "DPM action failed") }
    private fun handle(json: String, release: Boolean): String {
        val command = try { JSONObject(json) } catch (_: JSONException) { return err("invalid_request", "command is not valid JSON") }
        val context = AppContext.require()
        val setting = command.optString("setting", "")
        if (setting.isBlank()) return err("invalid_request", "missing setting")
        val scope = command.optString("scope", "")
        if (scope != "device" && scope != "profile") return err("invalid_request", "scope must be device or profile")
        val role = ManagementRole.resolve(context)
        if (role == ManagementRole.NONE) return err("unsupported_scope", "device has no device owner or profile owner role")
        if (role == ManagementRole.WORK_PROFILE && scope == "device") return err("unsupported_scope", "device scope requires device owner")
        if (!release && (!command.has("value") || command.isNull("value"))) return err("invalid_request", "missing value")
        val restore = release && command.has("restore") && !command.isNull("restore")
        val value = if (release && !restore) JSONObject.NULL else command.opt(if (release) "restore" else "value")
        return try { execute(context, setting, scope, value, release && !restore, role) }
        catch (e: SecurityException) { err("unsupported_scope", e.message ?: "permission denied by DevicePolicyManager") }
        catch (_: PackageManager.NameNotFoundException) { err("invalid_value", "package not found") }
        catch (e: IllegalArgumentException) { err("invalid_value", e.message ?: "invalid value") }
        catch (e: JSONException) { err("invalid_value", e.message ?: "invalid JSON value") }
        catch (e: Throwable) { err("operation_failed", e.message ?: "DPM operation failed") }
    }
    private fun execute(context: Context, setting: String, scope: String, value: Any?, release: Boolean, role: String): String {
        val dpm = context.getSystemService(DevicePolicyManager::class.java) ?: return err("unsupported_api", "DevicePolicyManager unavailable")
        val admin = ComponentName(context, MdmDeviceAdminReceiver::class.java)
        val ledger = EffectLedger(context); val key = EffectLedger.key(scope, setting)
        val ownerOnly = setting in DEVICE_OWNER_SETTINGS; val profileOnly = setting in PROFILE_OWNER_SETTINGS
        if ((ownerOnly && role != ManagementRole.DEVICE_OWNER) || (profileOnly && role != ManagementRole.WORK_PROFILE)) {
            return err("unsupported_scope", if (ownerOnly) "setting requires device owner" else "setting requires profile owner")
        }
        fun flag(name: String) = !release && bool(value, name)
        when (setting) {
            "cameraDisabled" -> { val d = flag("cameraDisabled"); dpm.setCameraDisabled(admin, d); return ok("camera_disabled" to try { dpm.getCameraDisabled(admin) } catch (_: Throwable) { d }) }
            "statusBarDisabled" -> { val d = flag("statusBarDisabled"); return if (dpm.setStatusBarDisabled(admin, d)) ok("status_bar_disabled" to d) else err("operation_failed", "status bar could not be changed") }
            "usbFileTransferDisabled", "connectivity.usbFileTransferDisabled" -> return applyUsbFileTransfer(dpm, admin, flag("usbFileTransferDisabled"))
            "bluetoothDisabled", "connectivity.bluetoothDisabled" -> return ok("bluetooth_disabled" to setRestriction(dpm, admin, UserManager.DISALLOW_BLUETOOTH, flag("bluetoothDisabled")))
            "wifiDisabled", "connectivity.wifiDisabled" -> return applyWifiDisabled(dpm, admin, flag("wifiDisabled"))
            "tetheringDisabled" -> {
                val d = flag("tetheringDisabled"); applyRestriction(dpm, admin, UserManager.DISALLOW_CONFIG_TETHERING, d); if (Build.VERSION.SDK_INT >= 33) applyRestriction(dpm, admin, "no_wifi_tethering", d)
                return ok("tethering_disabled" to restrictionActive(dpm, admin, UserManager.DISALLOW_CONFIG_TETHERING))
            }
            "keyguardDisabledFeatures" -> {
                val flags = if (release) 0 else DpmPureParsers.keyguardFeatureMask(strList(value, "keyguardDisabledFeatures")) ?: return err("invalid_value", "unknown keyguard feature")
                dpm.setKeyguardDisabledFeatures(admin, flags); return ok("keyguard_disabled_features" to dpm.getKeyguardDisabledFeatures(admin))
            }
            "biometrics.disabled" -> {
                val mask = DpmPureParsers.keyguardBiometricMask(); val current = dpm.getKeyguardDisabledFeatures(admin)
                dpm.setKeyguardDisabledFeatures(admin, if (flag("biometrics.disabled")) current or mask else current and mask.inv())
                return ok("biometrics_disabled" to ((dpm.getKeyguardDisabledFeatures(admin) and mask) != 0))
            }
            "passwords.quality", "workProfile.passwordQuality" -> {
                val quality = if (release) DevicePolicyManager.PASSWORD_QUALITY_UNSPECIFIED else DpmPureParsers.passwordQuality(str(value, setting)) ?: return err("invalid_value", "unknown password quality")
                dpm.setPasswordQuality(admin, quality); return ok("password_quality" to dpm.getPasswordQuality(admin))
            }
            "passwords.minimumLength" -> return intPolicy(if (release) 0 else intValue(value, setting), "password_minimum_length", { dpm.setPasswordMinimumLength(admin, it) }, { dpm.getPasswordMinimumLength(admin) })
            "passwords.expirationTimeout", "workProfile.passwordExpirationTimeout" -> {
                val seconds = if (release) 0L else asUInt(value) ?: throw IllegalArgumentException("$setting expects a non-negative integer")
                dpm.setPasswordExpirationTimeout(admin, seconds * 1000L); return ok("password_expiration_timeout_ms" to dpm.getPasswordExpirationTimeout(admin))
            }
            "passwords.historyLength" -> return intPolicy(if (release) 0 else intValue(value, setting), "password_history_length", { dpm.setPasswordHistoryLength(admin, it) }, { dpm.getPasswordHistoryLength(admin) })
            "passwords.maxFailedAttempts", "storage.failedPasswordWipe", "workProfile.maximumFailedPasswordsForWipe" -> return intPolicy(if (release) 0 else intValue(value, setting), "maximum_failed_passwords_for_wipe",
                { dpm.setMaximumFailedPasswordsForWipe(admin, it) }, { dpm.getMaximumFailedPasswordsForWipe(admin) })
            "workProfile.crossProfileDataSharingDisabled" -> {
                val d = flag("workProfile.crossProfileDataSharingDisabled")
                applyRestriction(dpm, admin, UserManager.DISALLOW_CROSS_PROFILE_COPY_PASTE, d); applyRestriction(dpm, admin, UserManager.DISALLOW_SHARE_INTO_MANAGED_PROFILE, d)
                dpm.setCrossProfileCallerIdDisabled(admin, d); dpm.setCrossProfileContactsSearchDisabled(admin, d); dpm.setBluetoothContactSharingDisabled(admin, d)
                return ok("cross_profile_data_sharing_disabled" to d)
            }
            "encryptionPolicy" -> {
                if (release) return err("unsupported_setting", "encryptionPolicy cannot be released")
                val policy = str(value, "encryptionPolicy"); if (policy != "ENABLED" && policy != "REQUIRED") return err("invalid_value", "unknown encryption policy")
                val status = dpm.setStorageEncryption(admin, true)
                if (status == DevicePolicyManager.ENCRYPTION_STATUS_UNSUPPORTED) return err("unsupported_api", "storage encryption is not supported")
                return ok("storage_encryption_status" to status)
            }
            "storage.disableDownload" -> return ok("downloads_disabled" to
                setRestriction(dpm, admin, UserManager.DISALLOW_INSTALL_UNKNOWN_SOURCES, flag("storage.disableDownload")))
            "appRestrictions" -> {
                val desired = if (release) emptyMap() else parseAppRestrictions(value) ?: return err("invalid_value", "appRestrictions expects an object keyed by package")
                val previous = parseStringArray(ledger.get(key)).toSet(); val packages = desired.keys
                for (pkg in previous - packages) dpm.setApplicationRestrictions(admin, pkg, Bundle())
                for ((pkg, bundle) in desired) dpm.setApplicationRestrictions(admin, pkg, bundle)
                ledger.set(key, if (release) null else JSONArray(packages.toList()).toString()); return ok("packages" to packages.sorted())
            }
            "allowedApps" -> {
                val allow = if (release) null else strList(value, setting)
                if (allow != null && allow.any { !DpmPureParsers.validPackageName(it) }) return err("invalid_value", "allowedApps contains an invalid package name")
                val packages = launchablePackages(context); val previous = parseStringArray(ledger.get(key))
                val suspended = if (allow == null) emptyList() else packages.filter { it !in allow.toSet() }.sorted()
                unsuspendInstalled(context, dpm, admin, previous.toSet() - suspended.toSet())
                if (!suspendPackages(dpm, admin, suspended)) return err("operation_failed", "some packages could not be suspended")
                ledger.set(key, if (allow == null) null else JSONArray(suspended).toString()); return ok("suspended" to suspended)
            }
            "blockedApps" -> {
                val desired = if (release) emptyList() else strList(value, setting)
                if (desired.any { !DpmPureParsers.validPackageName(it) }) return err("invalid_value", "blockedApps contains an invalid package name")
                val previous = parseStringArray(ledger.get(key)); val installed = desired.filter { packageInstalled(context, it) }.distinct()
                unsuspendInstalled(context, dpm, admin, previous.toSet() - installed.toSet())
                if (!suspendPackages(dpm, admin, installed)) return err("operation_failed", "some packages could not be suspended")
                ledger.set(key, if (release) null else JSONArray(installed).toString()); return ok("blocked" to installed)
            }
            "permissions.deny", "permissions.grant" -> {
                val entries = if (release) emptyList() else strList(value, setting); val previous = parseStringArray(ledger.get(key))
                for (entry in previous.filter { it !in entries.toSet() }) { val (pkg, permission) = permissionEntry(entry); dpm.setPermissionGrantState(admin, pkg, permission, DevicePolicyManager.PERMISSION_GRANT_STATE_DEFAULT) }
                val state = if (setting == "permissions.grant") DevicePolicyManager.PERMISSION_GRANT_STATE_GRANTED else DevicePolicyManager.PERMISSION_GRANT_STATE_DENIED
                for (entry in entries) { val (pkg, permission) = permissionEntry(entry); if (!dpm.setPermissionGrantState(admin, pkg, permission, state)) return err("operation_failed", "permission grant state was rejected") }
                ledger.set(key, if (release || entries.isEmpty()) null else JSONArray(entries).toString()); return ok("entries" to entries)
            }
            "updates.freezePeriods" -> {
                val window = currentInstallWindow(dpm); if (release) return setUpdatePolicy(dpm, admin, window, emptyList(), SystemUpdatePolicy.createAutomaticInstallPolicy())
                val periods = parseFreezePeriods(value) ?: return err("invalid_value", "updates.freezePeriods expects freeze periods")
                return setUpdatePolicy(dpm, admin, window, periods, SystemUpdatePolicy.createPostponeInstallPolicy())
            }
            "updates.installWindow" -> {
                val window = if (release) null else parseInstallWindow(value) ?: return err("invalid_value", "updates.installWindow expects start and end times")
                val freeze = dpm.getSystemUpdatePolicy()?.freezePeriods ?: emptyList()
                return setUpdatePolicy(dpm, admin, window, freeze, if (freeze.isEmpty()) SystemUpdatePolicy.createAutomaticInstallPolicy() else SystemUpdatePolicy.createPostponeInstallPolicy())
            }
            "kiosk.allowedPackages" -> {
                val packages = if (release) emptyList() else strList(value, setting); if (packages.any { !DpmPureParsers.validPackageName(it) }) return err("invalid_value", "kiosk.allowedPackages contains an invalid package name")
                val clean = packages.distinct().sorted(); dpm.setLockTaskPackages(admin, clean.toTypedArray()); return ok("lock_task_packages" to clean)
            }
            "kiosk.lockTask" -> {
                val enabled = flag("kiosk.lockTask"); dpm.setLockTaskFeatures(admin, DevicePolicyManager.LOCK_TASK_FEATURE_NONE)
                return ok("lock_task" to enabled, "lock_task_features" to dpm.getLockTaskFeatures(admin))
            }
            "wifi.networks" -> {
                val networks = if (release) emptyList() else parseWifiNetworks(value) ?: return err("invalid_value", "wifi.networks expects network definitions")
                return applyWifiNetworks(context, networks)
            }
            "vpn.alwaysOn" -> {
                if (release) { dpm.setAlwaysOnVpnPackage(admin, null, false); return ok("vpn_package" to null) }
                val config = value as? JSONObject ?: return err("invalid_value", "vpn.alwaysOn expects an object")
                val pkg = config.optString("package", "").ifBlank { config.optString("package_name", "") }
                if (pkg.isBlank()) { dpm.setAlwaysOnVpnPackage(admin, null, false); return ok("vpn_package" to null) }
                if (!DpmPureParsers.validPackageName(pkg)) return err("invalid_value", "invalid VPN package name")
                val lockdown = config.optBoolean("lockdown", false); val allowlist = config.optJSONArray("allowed_packages") ?: config.optJSONArray("allowedApps")
                if (allowlist != null) {
                    val packages = (0 until allowlist.length()).mapNotNull { allowlist.optString(it, "").takeIf { item -> item.isNotBlank() } }.toCollection(LinkedHashSet())
                    dpm.setAlwaysOnVpnPackage(admin, pkg, lockdown, packages)
                } else dpm.setAlwaysOnVpnPackage(admin, pkg, lockdown)
                return ok("vpn_package" to dpm.getAlwaysOnVpnPackage(admin), "lockdown" to dpm.isAlwaysOnVpnLockdownEnabled(admin))
            }
            "proxy.global" -> {
                if (release) { dpm.setRecommendedGlobalProxy(admin, null); return ok("proxy" to null) }
                val proxy = parseProxy(value) ?: return err("invalid_value", "proxy.global expects host and port or pac_url")
                dpm.setRecommendedGlobalProxy(admin, proxy); return ok("proxy_set" to true)
            }
            "certificates.caCertificates" -> {
                val certs = if (release) emptyList() else strList(value, setting); val decoded = certs.map { decodeCertificate(it) ?: return err("invalid_value", "invalid CA certificate") }
                val previous = parseStringArray(ledger.get(key)).toSet()
                for (old in previous - certs.toSet()) { val bytes = decodeCertificate(old) ?: continue; if (dpm.hasCaCertInstalled(admin, bytes)) dpm.uninstallCaCert(admin, bytes) }
                for ((index, cert) in certs.withIndex()) { val bytes = decoded[index]; if (!dpm.hasCaCertInstalled(admin, bytes) && !dpm.installCaCert(admin, bytes)) return err("operation_failed", "CA certificate was rejected") }
                ledger.set(key, if (release) null else JSONArray(certs).toString()); return ok("installed" to certs.size)
            }
            "delegatedGrants" -> {
                val grants = if (release) emptyMap() else parseDelegatedGrants(value) ?: return err("invalid_value", "delegatedGrants expects (package, scope) grants")
                val previous = parseDelegatedLedger(ledger.get(key))
                for (pkg in previous.keys - grants.keys) dpm.setDelegatedScopes(admin, pkg, emptyList())
                for ((pkg, scopes) in grants) dpm.setDelegatedScopes(admin, pkg, scopes.sorted())
                ledger.set(key, if (release) null else JSONObject(grants.mapValues { it.value.toList() }).toString()); return ok("grants" to grants.mapValues { it.value.sorted() })
            }
            "management.maximumSyncIntervalMinutes" -> {
                val minutes = if (release) 60L else asUInt(value) ?: return err("invalid_value", "management.maximumSyncIntervalMinutes expects an integer")
                if (minutes < 1) return err("invalid_value", "interval must be positive")
                ScheduleAdapter.schedulePeriodicSync(context, minutes); return ok("maximum_sync_interval_minutes" to minutes)
            }
            "management.requireStrongBox" -> {
                val required = flag("management.requireStrongBox")
                if (required && !PlatformBridge.hasStrongBox(context.packageManager)) return err("unsupported_api", "StrongBox is not available on this device")
                return ok("require_strongbox" to required)
            }
            "management.playIntegrityEnabled" -> {
                if (flag("management.playIntegrityEnabled")) {
                    if (!PlatformBridge.isPackageInstalled(context.packageManager, "com.google.android.gms")) return err("play_services_missing", "Google Play Services is not installed")
                    return err("unsupported_api", "Play Integrity integration is not enabled")
                }
                return ok("play_integrity_enabled" to false)
            }
            else -> return err("unsupported_setting", "unknown setting")
        }
    }
    private fun ok(vararg v: Pair<String, Any?>) = JSONObject().put("ok", true).put("observed", JSONObject.wrap(mapOf(*v)) ?: JSONObject.NULL).toString()
    private fun err(code: String, message: String) = errorJson(code, message)
    private fun bool(value: Any?, name: String) = value as? Boolean ?: throw IllegalArgumentException("$name expects a boolean")
    private fun str(value: Any?, name: String) = value as? String ?: throw IllegalArgumentException("$name expects a string")
    private fun strList(value: Any?, name: String) = asStringList(value) ?: throw IllegalArgumentException("$name expects a string array")
    private fun intValue(value: Any?, name: String) = (asUInt(value) ?: throw IllegalArgumentException("$name expects a non-negative integer")).coerceAtMost(Int.MAX_VALUE.toLong()).toInt()
    private fun intPolicy(value: Int, key: String, set: (Int) -> Unit, get: () -> Int) = run { set(value); ok(key to get()) }
    private fun permissionEntry(entry: String) = DpmPureParsers.splitPackagePermission(entry) ?: throw IllegalArgumentException("invalid package.permission entry")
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
        val changed = try { dpm.setGlobalSetting(admin, Settings.Global.WIFI_ON, if (disabled) "0" else "1"); true } catch (_: SecurityException) { false }
        val active = restrictionActive(dpm, admin, UserManager.DISALLOW_CHANGE_WIFI_STATE)
        if (disabled && !changed && !active) return err("unsupported_api", "Wi-Fi cannot be disabled on this device")
        return ok("wifi_disabled" to active, "wifi_setting_changed" to changed)
    }
    private fun applyRestriction(dpm: DevicePolicyManager, admin: ComponentName, key: String, enabled: Boolean) = if (enabled) dpm.addUserRestriction(admin, key) else dpm.clearUserRestriction(admin, key)
    private fun setRestriction(dpm: DevicePolicyManager, admin: ComponentName, key: String, enabled: Boolean) = applyRestriction(dpm, admin, key, enabled).let { restrictionActive(dpm, admin, key) }
    private fun restrictionActive(dpm: DevicePolicyManager, admin: ComponentName, key: String): Boolean = try { dpm.getUserRestrictions(admin).getBoolean(key, false) } catch (_: Throwable) { false }
    private fun asStringList(value: Any?): List<String>? {
        val array = value as? JSONArray ?: return null
        return (0 until array.length()).map { array.opt(it) as? String ?: return null }
    }
    private fun asUInt(value: Any?): Long? {
        val number = value as? Number ?: return null; val double = number.toDouble()
        return if (double < 0 || double != Math.floor(double) || double > Long.MAX_VALUE.toDouble()) null else number.toLong()
    }
    private fun parseStringArray(raw: String?): List<String> = raw?.takeIf { it.isNotBlank() }
        ?.let { try { JSONArray(it) } catch (_: JSONException) { null } }
        ?.let { array -> (0 until array.length()).mapNotNull { array.opt(it) as? String } } ?: emptyList()
    private fun parseAppRestrictions(value: Any?): Map<String, Bundle>? {
        val obj = value as? JSONObject ?: return null
        val singlePackage = obj.optString("package", ""); val single = obj.optJSONObject("restrictions")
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
    private fun bundleFromJson(obj: JSONObject) = Bundle().also { b -> for (k in obj.keys().asSequence()) putBundleValue(b, k, obj.opt(k)) }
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
            items.all { it is Number && it.toDouble() == Math.floor(it.toDouble()) } -> bundle.putIntegerArrayList(key, items.mapTo(ArrayList()) { (it as Number).toInt() })
            else -> bundle.putString(key, array.toString())
        }
    }
    private fun launchablePackages(context: Context): List<String> = context.packageManager.queryIntentActivities(Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER), 0).map { it.activityInfo.packageName }.filter { it != context.packageName }.distinct().sorted()
    private fun packageInstalled(context: Context, packageName: String): Boolean = PlatformBridge.isPackageInstalled(context.packageManager, packageName)
    private fun unsuspendInstalled(context: Context, dpm: DevicePolicyManager, admin: ComponentName, packages: Collection<String>) {
        val installed = packages.filter { packageInstalled(context, it) }
        if (installed.isNotEmpty()) dpm.setPackagesSuspended(admin, installed.toTypedArray(), false)
    }
    private fun suspendPackages(dpm: DevicePolicyManager, admin: ComponentName, packages: List<String>): Boolean = packages.isEmpty() || dpm.setPackagesSuspended(admin, packages.toTypedArray(), true).isEmpty()
    private fun parseFreezePeriods(value: Any?): List<FreezePeriod>? {
        val array = (value as? JSONArray) ?: (value as? JSONObject)?.let { it.optJSONArray("periods") ?: it.optJSONArray("freeze_periods") ?: it.optJSONArray("freezePeriods") } ?: return null
        return (0 until array.length()).map { index ->
            val item = array.optJSONObject(index) ?: return null
            val start = parseMonthDayValue(item.opt("start") ?: item.opt("start_month_day")) ?: return null
            val end = parseMonthDayValue(item.opt("end") ?: item.opt("end_month_day")) ?: return null
            FreezePeriod(start, end)
        }
    }
    private fun parseMonthDayValue(value: Any?): MonthDay? = when (value) {
        is String -> DpmPureParsers.parseMonthDay(value)
        is JSONObject -> { val month = value.optInt("month", 0); val day = value.optInt("day", 0); if (month in 1..12 && day in 1..31) try { MonthDay.of(month, day) } catch (_: Exception) { null } else null }
        else -> null
    }
    private fun currentInstallWindow(dpm: DevicePolicyManager): Pair<Int, Int>? = dpm.getSystemUpdatePolicy()?.takeIf { it.policyType == SystemUpdatePolicy.TYPE_INSTALL_WINDOWED }?.let { it.installWindowStart to it.installWindowEnd }
    private fun setUpdatePolicy(dpm: DevicePolicyManager, admin: ComponentName, window: Pair<Int, Int>?, freeze: List<FreezePeriod>, fallback: SystemUpdatePolicy): String {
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
        val p = dpm.getSystemUpdatePolicy(); return ok("policy_type" to p?.policyType, "install_window_start" to p?.installWindowStart, "install_window_end" to p?.installWindowEnd, "freeze_periods" to p?.freezePeriods?.size)
    }
    private data class WifiDefinition(val ssid: String, val security: String, val password: String?, val hidden: Boolean)
    private fun parseWifiNetworks(value: Any?): List<WifiDefinition>? {
        val array = (value as? JSONArray) ?: (value as? JSONObject)?.optJSONArray("networks") ?: return null
        return (0 until array.length()).map { index ->
            val item = array.optJSONObject(index) ?: return null
            val ssid = item.optString("ssid", ""); val security = item.optString("security", "")
            if (ssid.isEmpty() || security.isEmpty()) return null
            val config = item.optJSONObject("config") ?: JSONObject()
            val password = firstString(config, "password", "passphrase", "psk", "preSharedKey") ?: firstString(item, "password", "passphrase")
            WifiDefinition(ssid, security, password, config.optBoolean("hidden", config.optBoolean("hiddenSSID", false)))
        }
    }
    private fun applyWifiNetworks(context: Context, definitions: List<WifiDefinition>): String {
        val wifiManager = context.getSystemService(WifiManager::class.java) ?: return err("unsupported_api", "WifiManager unavailable")
        val suggestions = definitions.map { definition ->
            val normalized = DpmPureParsers.normalizeWifiSecurity(definition.security) ?: return err("unsupported_setting", "unsupported Wi-Fi security")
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
            if (status != WifiManager.STATUS_NETWORK_SUGGESTIONS_SUCCESS) return err("operation_failed", "Wi-Fi suggestions were rejected (status " + status + ")")
        }
        return ok("network_count" to suggestions.size)
    }
    private fun parseProxy(value: Any?): ProxyInfo? {
        val obj = value as? JSONObject ?: return null
        firstString(obj, "pac_url", "pacUrl")?.let { pac -> return try { ProxyInfo.buildPacProxy(Uri.parse(pac)) } catch (_: Exception) { null } }
        val host = firstString(obj, "host") ?: return null
        val port = obj.optInt("port", -1)
        if (port !in 1..65535) return null
        val exclusions = obj.optJSONArray("exclusions") ?: obj.optJSONArray("exclusion_list") ?: obj.optJSONArray("exclusionList")
        val list = exclusions?.let { array -> (0 until array.length()).mapNotNull { array.optString(it, "").takeIf { item -> item.isNotEmpty() } } } ?: emptyList()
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
data class DeclarationUi(val id: String, val token: String, val state: String, val error: String?)
data class CertificateUi(val alias: String?, val backing: String?, val expiresAt: String?)
data class DiscoveryUi(
    val tenantName: String?, val tenantId: String?, val serverUrl: String?, val domain: String?,
    val supportedModes: List<String>, val selectedMode: String?, val email: String?,)
data class EnrollmentUi(val authorizationUrl: String?, val status: String?, val error: String?, val mode: String?, val email: String?)
data class Snapshot(
    val enrolled: Boolean = false, val serverUrl: String? = null, val tenantName: String? = null,
    val tenantId: String? = null, val deviceId: String? = null, val mode: String? = null,
    val lastSyncAt: String? = null, val lastError: String? = null, val lastErrorDetail: String? = null,
    val syncInProgress: Boolean = false, val userUnenrollAllowed: Boolean = true,
    val desired: List<DeclarationUi> = emptyList(), val declarations: List<DeclarationUi> = emptyList(),
    val certificate: CertificateUi? = null, val discovery: DiscoveryUi? = null, val enrollmentInProgress: EnrollmentUi? = null,)
object SnapshotParser {
    fun parse(json: String): Snapshot {
        val root = parseJsonObject(json) ?: return Snapshot(lastError = "invalid_snapshot")
        val enrollment = root.optJSONObject("enrollment_in_progress") ?: root.optJSONObject("enrollmentInProgress")
        return Snapshot(enrolled = root.optBoolean("enrolled", false), serverUrl = stringOrNull(root, "server_url", "serverUrl"), tenantName = stringOrNull(root, "tenant_name", "tenantName"),
            tenantId = stringOrNull(root, "tenant_id", "tenantId"), deviceId = stringOrNull(root, "device_id", "deviceId"), mode = stringOrNull(root, "mode"), lastSyncAt = stringOrNull(root, "last_sync_at", "lastSyncAt"),
            lastError = stringOrNull(root, "last_error", "lastError"), lastErrorDetail = stringOrNull(root, "last_error_detail", "lastErrorDetail"), syncInProgress = root.optBoolean("sync_in_progress", root.optBoolean("syncInProgress", false)),
            userUnenrollAllowed = root.optBoolean("user_unenroll_allowed", true), desired = parseDeclarations(root.optJSONArray("desired")), declarations = parseDeclarations(root.optJSONArray("declarations")),
            certificate = root.optJSONObject("certificate")?.let { CertificateUi(stringOrNull(it, "alias"), stringOrNull(it, "backing"), stringOrNull(it, "expires_at", "expiresAt")) }, discovery = root.optJSONObject("discovery")?.let(::parseDiscovery),
            enrollmentInProgress = enrollment?.let(::parseEnrollment),)
    }
    private fun parseDeclarations(array: JSONArray?): List<DeclarationUi> = array?.let { list -> (0 until list.length()).mapNotNull { index ->
            val item = list.optJSONObject(index) ?: return@mapNotNull null
            val id = stringOrNull(item, "id") ?: return@mapNotNull null
            DeclarationUi(id, stringOrNull(item, "token") ?: "", stringOrNull(item, "state") ?: "unknown", stringOrNull(item, "error"))
        }
    } ?: emptyList()
    private fun parseDiscovery(obj: JSONObject): DiscoveryUi {
        val tenant = obj.optJSONObject("tenant")
        val modes = obj.optJSONArray("supported_modes") ?: obj.optJSONArray("supportedModes") ?: obj.optJSONArray("modes")
        return DiscoveryUi(tenantName = stringOrNull(obj, "tenant_name", "tenantName", "name") ?: tenant?.let { stringOrNull(it, "name") }, tenantId = stringOrNull(obj, "tenant_id", "tenantId") ?: tenant?.let { stringOrNull(it, "id") },
            serverUrl = stringOrNull(obj, "server_url", "serverUrl", "server"), domain = stringOrNull(obj, "domain"), supportedModes = stringList(modes), selectedMode = stringOrNull(obj, "mode"), email = stringOrNull(obj, "email"),)
    }
    private fun stringList(array: JSONArray?): List<String> = array?.let { list -> (0 until list.length()).mapNotNull { index -> list.optString(index, "").takeIf { it.isNotBlank() } }
    } ?: emptyList()
    private fun parseEnrollment(obj: JSONObject): EnrollmentUi = EnrollmentUi(authorizationUrl = stringOrNull(obj, "authorization_url", "authorizationUrl", "auth_url", "authUrl", "url"), status = stringOrNull(obj, "status", "stage", "state", "message"), error = stringOrNull(obj, "error"),
        mode = stringOrNull(obj, "mode"), email = stringOrNull(obj, "email"),)
    private fun stringOrNull(obj: JSONObject, vararg keys: String): String? = keys.firstNotNullOfOrNull { key -> if (!obj.has(key) || obj.isNull(key)) null else (obj.opt(key) as? String)?.takeIf { it.isNotBlank() }
    }
}
object DpmPureParsers {
    private val PACKAGE_PATTERN = Regex("[A-Za-z][A-Za-z0-9_]*(\\.[A-Za-z][A-Za-z0-9_]*)+")
    private val TIME_PATTERN = Regex("^(\\d{1,2}):(\\d{2})$")
    private val LONG_DATE_PATTERN = Regex("^\\d{4}-(\\d{2})-(\\d{2})$")
    private val SHORT_DATE_PATTERN = Regex("^(\\d{2})-(\\d{2})$")
    private val PASSWORD_QUALITIES = mapOf("UNSPECIFIED" to DevicePolicyManager.PASSWORD_QUALITY_UNSPECIFIED, "SOMETHING" to DevicePolicyManager.PASSWORD_QUALITY_SOMETHING, "NUMERIC" to DevicePolicyManager.PASSWORD_QUALITY_NUMERIC, "ALPHABETIC" to DevicePolicyManager.PASSWORD_QUALITY_ALPHABETIC,
        "ALPHANUMERIC" to DevicePolicyManager.PASSWORD_QUALITY_ALPHANUMERIC, "COMPLEX" to DevicePolicyManager.PASSWORD_QUALITY_COMPLEX,)
    private val DELEGATION_SCOPES = mapOf("app_restrictions" to DevicePolicyManager.DELEGATION_APP_RESTRICTIONS, "block_uninstall" to DevicePolicyManager.DELEGATION_BLOCK_UNINSTALL,
        "cert_install" to DevicePolicyManager.DELEGATION_CERT_INSTALL, "cert_selection" to DevicePolicyManager.DELEGATION_CERT_SELECTION, "enable_system_app" to DevicePolicyManager.DELEGATION_ENABLE_SYSTEM_APP, "install_existing_package" to DevicePolicyManager.DELEGATION_INSTALL_EXISTING_PACKAGE,
        "keep_uninstalled_packages" to DevicePolicyManager.DELEGATION_KEEP_UNINSTALLED_PACKAGES, "network_logging" to DevicePolicyManager.DELEGATION_NETWORK_LOGGING,
        "permission_grant" to DevicePolicyManager.DELEGATION_PERMISSION_GRANT, "security_logging" to DevicePolicyManager.DELEGATION_SECURITY_LOGGING, "package_access" to DevicePolicyManager.DELEGATION_PACKAGE_ACCESS,)
    fun validPackageName(name: String): Boolean = PACKAGE_PATTERN.matches(name)
    fun splitPackagePermission(entry: String): Pair<String, String>? {
        val text = entry.trim()
        if (text.isEmpty()) return null
        for (separator in listOf("::", ":", "|", "/", " ")) {
            val index = text.indexOf(separator)
            if (index <= 0) continue
            val pkg = text.substring(0, index).trim(); val permission = text.substring(index + separator.length).trim()
            if (validPackageName(pkg) && permission.contains(".")) return pkg to permission
        }
        val androidPermission = text.indexOf(".android.permission.")
        if (androidPermission > 0) {
            val pkg = text.substring(0, androidPermission); val permission = text.substring(androidPermission + 1)
            if (validPackageName(pkg) && permission.contains(".")) return pkg to permission
        }
        val customPermission = text.indexOf(".permission.")
        if (customPermission > 0) {
            val pkg = text.substring(0, customPermission)
            if (validPackageName(pkg)) return pkg to text
        }
        return null
    }
    fun splitPackageKey(entry: String): Pair<String, String>? {
        val text = entry.trim()
        fun pair(pkg: String, key: String): Pair<String, String>? = if (validPackageName(pkg) && key.isNotEmpty()) pkg to key else null
        val colon = text.indexOf(':')
        if (colon > 0) pair(text.substring(0, colon).trim(), text.substring(colon + 1).trim())?.let { return it }
        val lastDot = text.lastIndexOf('.')
        if (lastDot > 0 && lastDot < text.length - 1) pair(text.substring(0, lastDot), text.substring(lastDot + 1))?.let { return it }
        return null
    }
    fun normalizeWifiSecurity(security: String): String? = when (security.lowercase().filter { it.isLetterOrDigit() }) {
        "open", "none" -> "open"
        "wep" -> "wep"
        "wpa", "wpa2", "psk", "wpa2psk", "wpa2personal" -> "wpa2"
        "wpa3", "sae", "wpa3sae", "wpa3personal" -> "wpa3"
        "wpa2wpa3", "wpa3wpa2", "transition", "transitionmode", "wpa2wpa3personal" -> "transition"
        else -> null
    }
    fun parseTimeOfDay(text: String): Int? {
        val match = TIME_PATTERN.matchEntire(text.trim()) ?: return null
        val hour = match.groupValues[1].toIntOrNull() ?: return null; val minute = match.groupValues[2].toIntOrNull() ?: return null
        return if (hour in 0..23 && minute in 0..59) hour * 60 + minute else null
    }
    fun parseMonthDay(text: String): MonthDay? {
        val match = LONG_DATE_PATTERN.matchEntire(text.trim()) ?: SHORT_DATE_PATTERN.matchEntire(text.trim()) ?: return null
        val month = match.groupValues[1].toIntOrNull() ?: return null; val day = match.groupValues[2].toIntOrNull() ?: return null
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
    fun keyguardBiometricMask(): Int = DevicePolicyManager.KEYGUARD_DISABLE_FINGERPRINT or DevicePolicyManager.KEYGUARD_DISABLE_FACE or DevicePolicyManager.KEYGUARD_DISABLE_IRIS
}
data class UserErrorCopy(val title: String, val message: String)
object UserErrors {
    fun describe(rawCode: String?, detail: String? = null): UserErrorCopy? {
        val code = rawCode?.trim().orEmpty()
        if (code.isEmpty()) return null
        val (title, action) = when (code) {
            "discovery_not_found", "dns_not_found" -> "We couldn't find your organisation" to "Check that your work email address is correct."
            "invalid_email" -> "Check your work email" to "Enter your full work email address, like name@company.com, and try again."
            "discovery_domain_mismatch", "invalid_discovery", "invalid_host", "invalid_root_ca", "root_not_self_signed", "root_signature_invalid", "ca_pin_mismatch", "invalid_certificate", "invalid_certificate_pem", "tls_config",
            "tls_handshake" -> "We couldn't verify your organisation's Mattrax server" to "Try again in a moment."
            "offline" -> "You're offline" to "Connect to Wi-Fi or mobile data, then try again."
            "network_timeout" -> "The connection timed out" to "Check your internet connection and try again."
            "network_connect", "network_read", "network_write", "network_eof" -> "We couldn't connect to Mattrax" to "Check your internet connection and try again."
            "enrollment_denied" -> "Enrollment wasn't approved" to "Sign in with an account that can approve this device and try again."
            "enrollment_expired" -> "This enrollment request expired" to "Start again with a fresh enrollment link or QR code."
            "enrollment_state_mismatch", "enrollment_session_mismatch", "invalid_enroll_callback", "no_enrollment_in_progress", "invalid_enrollment", "enrollment_failed", "tenant_mismatch", "mode_mismatch" -> "We couldn't finish setting up this device" to "Start again from the beginning."
            "invalid_enroll_uri", "invalid_provisioning_extras" -> "This enrollment link isn't valid" to "You'll need a fresh enrollment link or QR code."
            "mode_not_supported", "mode_required" -> "This setup option isn't available" to "Choose a different setup option."
            "management_role_required", "management_role_mismatch" -> "This device isn't ready for Mattrax" to "It needs to be set up as a work profile or company-owned device first."
            "user_unenroll_disabled" -> "This device can't be removed here" to "Only your organisation can remove it from Mattrax."
            "not_enrolled" -> "This device isn't set up yet" to "Finish setting up this device first, then try again."
            "invalid_url" -> "The sign-in link isn't secure" to "Mattrax only opens secure HTTPS links. You'll need a fresh enrollment link."
            "missing_declaration", "invalid_response", "invalid_json" -> "Your organisation's Mattrax server sent invalid information" to "Try again."
            "engine_unavailable", "invalid_snapshot" -> "Mattrax couldn't start on this device" to "Reinstall the latest version of Mattrax and try again."
            "runtime", "state_poisoned", "storage_poisoned", "storage_open", "storage_read", "storage_write", "storage_corrupt", "storage_io", "storage_schema", "platform_bridge", "internal_error" -> "Mattrax hit a problem on this device" to "Restart the app and try again."
            "key_not_found", "key_encoding", "key_generation_failed", "invalid_keystore" -> "This device's management credentials are missing" to "This device may need to be set up again."
            "sse_unauthorized" -> "This device's management connection was refused" to "This device may need to be set up again."
            "conflicting-settings" -> "Some of your organisation's settings conflict" to "Your device policy needs to be fixed before it can be applied."
            "unsupported_android_version", "unsupported_management_mode" -> "Part of your organisation's policy isn't supported on this device" to "The policy or this device's Android setup may need updating."
            "operation_failed", "unsupported_scope", "unsupported_api", "unsupported_setting", "invalid_request", "invalid_value", "install_failed", "checksum_mismatch", "file_not_found", "unsupported_provider", "managed_google_play_unavailable",
            "play_services_missing", "play_store_missing", "package_installer_unavailable", "device_info_unavailable" -> "This device couldn't apply your organisation's settings" to "Try again."
            else -> when {
                code.startsWith("http_") -> describeHttp(code)
                code.startsWith("unknown_setting:") || code.startsWith("invalid_setting_value:") -> "Part of your organisation's policy isn't valid" to "The device policy needs to be checked before this device can apply it."
                else -> "Something went wrong" to "Try again."
            }
        }
        val showTechnical = code !in setOf("invalid_email", "offline", "not_enrolled")
        if (!showTechnical) return UserErrorCopy(title, action)
        val technical = if (detail.isNullOrBlank()) code else "$code — ${detail.trim().trimEnd('.')}"
        return UserErrorCopy(title, "$action Still stuck? Ask your IT administrator and mention: $technical.")
    }
    private fun describeHttp(code: String): Pair<String, String> {
        val status = code.removePrefix("http_").toIntOrNull()
        return when {
            status == 404 -> "We couldn't reach your organisation's Mattrax server" to "The server address may be wrong or unavailable."
            status == 401 || status == 403 -> "Your organisation's Mattrax server refused the request" to "This device may not be allowed to enroll."
            status == 429 -> "Too many attempts" to "Wait a few minutes and try again."
            status != null && status >= 500 -> "Your organisation's Mattrax server had a problem" to "Try again shortly."
            else -> "Your organisation's Mattrax server returned an error" to "Try again."
        }
    }
}
object DnsMessage {
    private const val TYPE_CNAME = 5
    private const val CLASS_IN = 1
    fun buildQuery(name: String, type: Int = TYPE_CNAME): ByteArray {
        val labels = name.trimEnd('.').split('.').filter { it.isNotEmpty() }
        val out = ByteArrayOutputStream()
        out.write(byteArrayOf(0x4d, 0x54, 0x01, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0))
        for (label in labels) {
            val bytes = label.toByteArray(StandardCharsets.US_ASCII)
            out.write(bytes.size and 0xff); out.write(bytes)
        }
        out.write(byteArrayOf(0, (type shr 8).toByte(), type.toByte(), 0, CLASS_IN.toByte()))
        return out.toByteArray()
    }
    fun parseCnameTargets(response: ByteArray): List<String> {
        if (response.size < 12) return emptyList()
        val questionCount = readU16(response, 4)
        val answerCount = readU16(response, 6)
        var offset = 12
        repeat(questionCount) {
            val decoded = decodeName(response, offset) ?: return emptyList()
            offset = decoded.second
            if (offset + 4 > response.size) return emptyList()
            offset += 4
        }
        val targets = ArrayList<String>()
        repeat(answerCount) {
            val decoded = decodeName(response, offset) ?: return emptyList()
            offset = decoded.second
            if (offset + 10 > response.size) return emptyList()
            val type = readU16(response, offset); val klass = readU16(response, offset + 2); val rdLength = readU16(response, offset + 8)
            val rdataStart = offset + 10
            if (rdataStart + rdLength > response.size) return emptyList()
            if (type == TYPE_CNAME && klass == CLASS_IN && rdLength > 0) {
                val target = decodeName(response, rdataStart) ?: return emptyList()
                if (target.first.isNotEmpty()) targets.add(target.first.lowercase())
            }
            offset = rdataStart + rdLength
        }
        return targets.distinct()
    }
    private fun readU16(data: ByteArray, offset: Int): Int = ((data[offset].toInt() and 0xff) shl 8) or (data[offset + 1].toInt() and 0xff)
    private fun decodeName(data: ByteArray, start: Int): Pair<String, Int>? {
        val labels = ArrayList<String>()
        var offset = start; var nextOffset = -1; var jumps = 0; var guard = 0
        while (offset in data.indices && guard++ < 256) {
            val length = data[offset].toInt() and 0xff
            if (length == 0) return labels.joinToString(".") to (if (nextOffset < 0) offset + 1 else nextOffset)
            if ((length and 0xc0) == 0xc0) {
                if (offset + 1 >= data.size) return null
                val pointer = ((length and 0x3f) shl 8) or (data[offset + 1].toInt() and 0xff)
                if (nextOffset < 0) nextOffset = offset + 2
                if (pointer !in data.indices) return null
                offset = pointer
                if (++jumps > 32) return null
                continue
            }
            if ((length and 0xc0) != 0 || offset + 1 + length > data.size) return null
            labels.add(String(data, offset + 1, length, StandardCharsets.UTF_8))
            offset += 1 + length
        }
        return null
    }
}
data class EnrollUriSummary(
    val kind: Kind, val server: String? = null, val mode: String? = null,
    val email: String? = null, val reason: String? = null,) {
    enum class Kind { BARE, EMAIL, TOKEN, CALLBACK, INVALID }
    val requiresConfirmation: Boolean get() = kind == Kind.EMAIL || kind == Kind.TOKEN
    val display: String get() = when (kind) {
        Kind.BARE -> "Open Mattrax enrollment setup"
        Kind.CALLBACK -> "Enrollment callback"
        Kind.TOKEN -> "Administrator enrollment link" + describe()
        Kind.EMAIL -> "Enrollment link" + describe()
        Kind.INVALID -> "Invalid enrollment link"
    }
    private fun describe(): String = listOfNotNull(server?.let { " for $it" }, email?.let { " for $it" }, mode?.let { " (" + modeLabel(it) + ")" }).joinToString("")
    companion object {
        fun modeLabel(mode: String): String = when (mode) {
            "work_profile" -> "work profile"; "device_owner" -> "device owner"; else -> mode
        }
    }
}
object EnrollUriInspector {
    private val RECOGNISED = setOf("v", "email", "token", "server", "ca", "mode", "session", "state", "code", "error")
    fun isCallbackUri(raw: String): Boolean = inspect(raw).kind == Kind.CALLBACK
    fun inspect(raw: String): EnrollUriSummary {
        val schemeEnd = raw.indexOf("://")
        if (schemeEnd <= 0 || !raw.substring(0, schemeEnd).equals("mattrax", ignoreCase = true)) return invalid("Unsupported URI scheme")
        val rest = raw.substring(schemeEnd + 3).substringBefore('#')
        val authorityPath = rest.substringBefore('?'); val query = rest.substringAfter('?', "")
        val host = authorityPath.substringBefore('/'); val path = authorityPath.substringAfter('/', "")
        if (!host.equals("enroll", ignoreCase = true)) return invalid("Unsupported enrollment host")
        val params = parseParams(query); val pathName = path.trim('/')
        if (pathName == "callback") return EnrollUriSummary(Kind.CALLBACK)
        if (pathName.isNotEmpty()) return invalid("Unknown enrollment path")
        if (params.isEmpty()) return EnrollUriSummary(Kind.BARE)
        if (params["v"] != "1") return EnrollUriSummary(Kind.INVALID, reason = "Unsupported enrollment link version; update the app")
        val mode = params["mode"]?.takeIf { it == "work_profile" || it == "device_owner" }
        val email = params["email"]?.takeIf { it.isNotBlank() }
        if (params.containsKey("token")) return EnrollUriSummary(Kind.TOKEN, server = params["server"]?.takeIf { it.startsWith("https://") }, mode = mode)
        if (email != null) return EnrollUriSummary(Kind.EMAIL, email = email, mode = mode)
        return invalid("Missing enrollment parameters")
    }
    private fun invalid(reason: String): EnrollUriSummary = EnrollUriSummary(Kind.INVALID, reason = reason)
    private fun parseParams(query: String): Map<String, String> {
        val result = LinkedHashMap<String, String>()
        for (pair in query.split('&')) {
            if (pair.isEmpty()) continue
            val equals = pair.indexOf('=')
            val key = percentDecode(if (equals >= 0) pair.substring(0, equals) else pair) ?: continue
            if (key !in RECOGNISED || result.containsKey(key)) continue
            val value = percentDecode(if (equals >= 0) pair.substring(equals + 1) else "") ?: continue
            result[key] = value
        }
        return result
    }
    private fun percentDecode(input: String): String? {
        val bytes = ByteArrayOutputStream(); var index = 0
        while (index < input.length) {
            val char = input[index]
            when {
                char == '%' -> {
                    if (index + 2 >= input.length) return null
                    val high = input[index + 1].digitToIntOrNull(16) ?: return null
                    val low = input[index + 2].digitToIntOrNull(16) ?: return null
                    bytes.write((high shl 4) or low); index += 3
                }
                char == '+' -> { bytes.write(' '.code); index++ }
                else -> { val encoded = char.toString().toByteArray(StandardCharsets.UTF_8); bytes.write(encoded, 0, encoded.size); index++ }
            }
        }
        return try {
            StandardCharsets.UTF_8.newDecoder().onMalformedInput(CodingErrorAction.REPORT).onUnmappableCharacter(CodingErrorAction.REPORT).decode(ByteBuffer.wrap(bytes.toByteArray())).toString()
        } catch (_: Exception) { null }
    }
}
object ProvisioningExtras {
    val KEYS: List<String> = listOf("server", "token", "ca", "mode")
    fun extract(values: Map<String, String?>): Map<String, String> = KEYS.mapNotNull { key -> values[key]?.takeIf { it.isNotBlank() }?.let { key to it } }.toMap()
}
object ProvisioningIntentExtractor {
    fun extract(intent: Intent?): Map<String, String> {
        if (intent == null) return emptyMap()
        val values = HashMap<String, String?>()
        for (key in ProvisioningExtras.KEYS) intent.getStringExtra(key)?.let { values[key] = it }
        for (extra in listOf(DevicePolicyManager.EXTRA_PROVISIONING_ADMIN_EXTRAS_BUNDLE, DeviceAdminReceiver.EXTRA_TRANSFER_OWNERSHIP_ADMIN_EXTRAS_BUNDLE)) {
            val bundle = intent.getBundleExtra(extra) ?: continue
            for (key in ProvisioningExtras.KEYS) if (values[key] == null) bundle.getString(key)?.let { values[key] = it }
        }
        return ProvisioningExtras.extract(values)
    }
}
object EnrollmentIntents {
    private fun intent(kind: String, configure: JSONObject.() -> Unit = {}): String = JSONObject().put("kind", kind).apply(configure).toString()
    fun syncNow(): String = intent("sync_now")
    fun unenroll(): String = intent("unenroll")
    fun screenOpened(): String = intent("screen_opened")
    fun enrollUri(uri: String): String = intent("enroll_uri") { put("uri", uri) }
    fun enrollCallback(uri: String): String = intent("enroll_callback") { put("uri", uri) }
    fun enrollEmail(email: String, mode: String): String = intent("enroll_email") { put("email", email); put("mode", mode) }
    fun enrollProvisioning(extras: Map<String, String>): String {
        val safe = ProvisioningExtras.extract(extras)
        return intent("enroll_provisioning") {
            put("extras", JSONObject().apply { for (key in ProvisioningExtras.KEYS) safe[key]?.let { put(key, it) } })
        }
    }
}
private val MODES = listOf("work_profile", "device_owner")
private val LightColors = lightColorScheme(primary = Color(0xFF3F4EA8), onPrimary = Color.White, secondary = Color(0xFF58617A), background = Color(0xFFF8F7FF), surface = Color(0xFFF8F7FF), error = Color(0xFFBA1A1A),)
private val DarkColors = darkColorScheme(primary = Color(0xFFBAC3FF), secondary = Color(0xFFC0C6DD), background = Color(0xFF121318), surface = Color(0xFF121318),)
@Composable fun MattraxTheme(content: @Composable () -> Unit) {
    MaterialTheme(colorScheme = if (isSystemInDarkTheme()) DarkColors else LightColors, content = content)
}
@Composable fun MdmApp(model: MdmViewModel) {
    val snapshot = model.snapshot
    var email by rememberSaveable { mutableStateOf("") }
    var mode by rememberSaveable { mutableStateOf("work_profile") }
    var confirmedDiscoveryKey by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(Unit) {
        model.onScreenOpened()
        while (true) { delay(1000); model.refresh() }
    }
    val discovery = snapshot.discovery
    val enrollment = snapshot.enrollmentInProgress
    val discoveryKey = discovery?.let {
        listOf(it.tenantId ?: "", it.serverUrl ?: "", enrollment?.mode ?: mode, enrollment?.authorizationUrl ?: "").joinToString("|")
    }
    Surface(modifier = Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
        Box(modifier = Modifier.fillMaxSize().safeDrawingPadding()) {
            if (model.busy) LinearProgressIndicator(Modifier.fillMaxWidth().align(Alignment.TopCenter))
            when {
                snapshot.enrolled -> EnrolledScreen(snapshot, model::submitSyncNow, model::submitUnenroll)
                discovery != null && (enrollment == null || confirmedDiscoveryKey != discoveryKey) -> DiscoveryScreen(snapshot = snapshot, discovery = discovery, email = email, mode = enrollment?.mode ?: mode, fixedMode = enrollment?.let { it.mode ?: mode }, onEmailChange = { email = it },
                    onConfirm = if (enrollment == null) { confirmEmail, confirmMode -> email = confirmEmail; mode = confirmMode; model.submitEnrollEmail(confirmEmail, confirmMode)
                    } else { _, _ -> confirmedDiscoveryKey = discoveryKey; email = "" },)
                enrollment != null -> EnrollmentScreen(snapshot, enrollment, model::submitEnrollCallback)
                else -> SetupScreen(snapshot = snapshot, email = email, mode = mode, onEmailChange = { email = it }, onModeChange = { mode = it }, onContinue = { model.submitEnrollEmail(email, mode) },)
            }
        }
    }
    model.pendingLink?.let { PendingLinkDialog(it, model::confirmPendingLink, model::dismissPendingLink) }
}
@Composable private fun ScrollScreen(content: @Composable ColumnScope.() -> Unit) {
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(24.dp), verticalArrangement = Arrangement.spacedBy(12.dp), content = content)
}
@Composable private fun SectionCard(content: @Composable ColumnScope.() -> Unit) {
    Card(Modifier.fillMaxWidth()) { Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp), content = content) }
}
@Composable private fun TenantInfo(name: String?, id: String?) {
    InfoRow("Tenant", name ?: id ?: "Unknown")
    if (name != null && id != null) InfoRow("Tenant ID", id)
}
@Composable private fun ModeOptions(modes: List<String>, selected: String, onSelect: (String) -> Unit, spaced: Boolean = true) {
    for (option in modes) {
        ModeCard(option, modeTitle(option), modeDescription(option), selected == option, onSelect)
        if (spaced && option != modes.last()) Spacer(Modifier.height(12.dp))
    }
}
@Composable private fun SetupScreen(snapshot: Snapshot, email: String, mode: String, onEmailChange: (String) -> Unit, onModeChange: (String) -> Unit, onContinue: () -> Unit,) {
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(horizontal = 24.dp, vertical = 20.dp)) {
        Image(painter = painterResource(if (isSystemInDarkTheme()) R.drawable.brand_mattrax_white else R.drawable.brand_mattrax), contentDescription = "Mattrax", contentScale = ContentScale.Fit, modifier = Modifier.width(176.dp).height(27.dp),)
        Spacer(Modifier.height(32.dp))
        Text("Set up this device", style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.SemiBold)
        Spacer(Modifier.height(8.dp))
        Text("Enter your work email to connect this device to your organisation.", style = MaterialTheme.typography.bodyLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Spacer(Modifier.height(28.dp))
        EmailField(email, onEmailChange)
        Spacer(Modifier.height(28.dp))
        Text("How will this device be used?", style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
        Spacer(Modifier.height(12.dp))
        ModeOptions(MODES, mode, onModeChange)
        Spacer(Modifier.height(28.dp))
        snapshot.lastError?.let { code -> ErrorBanner(code, snapshot.lastErrorDetail); Spacer(Modifier.height(16.dp)) }
        Button(onClick = onContinue, enabled = email.isNotBlank() && mode in MODES, modifier = Modifier.fillMaxWidth().height(52.dp)) {
            Text("Continue", style = MaterialTheme.typography.titleMedium)
        }
    }
}
@Composable private fun EmailField(email: String, onEmailChange: (String) -> Unit) {
    OutlinedTextField(value = email, onValueChange = onEmailChange, modifier = Modifier.fillMaxWidth(), label = { Text("Work email") }, singleLine = true, keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Email))
}
@Composable private fun ModeCard(value: String, title: String, description: String, selected: Boolean, onSelect: (String) -> Unit) {
    val shape = RoundedCornerShape(16.dp)
    Surface(modifier = Modifier.fillMaxWidth().clip(shape).selectable(selected = selected, role = Role.RadioButton, onClick = { onSelect(value) }), shape = shape, color = if (selected) MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.35f) else MaterialTheme.colorScheme.surface,
        border = BorderStroke(width = if (selected) 2.dp else 1.dp, color = if (selected) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outlineVariant),) {
        Row(modifier = Modifier.padding(horizontal = 12.dp, vertical = 14.dp), verticalAlignment = Alignment.Top) {
            RadioButton(selected = selected, onClick = null)
            Spacer(Modifier.width(8.dp))
            Column(modifier = Modifier.weight(1f)) {
                Text(title, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
                Spacer(Modifier.height(4.dp))
                Text(description, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}
private fun modeTitle(mode: String): String = when (mode) { "device_owner" -> "Company-owned device"; else -> "Work profile" }
private fun modeDescription(mode: String): String = when (mode) {
    "device_owner" -> "For a phone provided by your organisation. Mattrax manages the whole device. " + "Setup will factory reset the device, erasing all data."
    else -> "For a phone you also use personally. Work apps and data stay separate, and Mattrax only manages the work side."
}
@Composable private fun ActionButton(text: String, onClick: () -> Unit, enabled: Boolean = true, outlined: Boolean = false) {
    if (outlined) OutlinedButton(onClick, enabled = enabled, modifier = Modifier.fillMaxWidth()) { Text(text) }
    else Button(onClick, enabled = enabled, modifier = Modifier.fillMaxWidth()) { Text(text) }
}
@Composable private fun DiscoveryScreen(snapshot: Snapshot, discovery: DiscoveryUi, email: String, mode: String, fixedMode: String?, onEmailChange: (String) -> Unit, onConfirm: (String, String) -> Unit,) {
    val availableModes = when {
        fixedMode != null -> listOf(fixedMode)
        discovery.supportedModes.isEmpty() -> MODES
        else -> discovery.supportedModes.filter { it in MODES }
    }
    val initialMode = listOfNotNull(fixedMode, discovery.selectedMode, mode).firstOrNull { it in availableModes } ?: availableModes.firstOrNull() ?: "work_profile"
    var selectedMode by remember(discovery, fixedMode) { mutableStateOf(initialMode) }
    val confirmEmail = discovery.email ?: email
    ScrollScreen {
        Text("Is this your organisation?", style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold)
        Text("Check the details below. You'll approve the connection after signing in.", style = MaterialTheme.typography.bodyMedium)
        SectionCard {
            TenantInfo(discovery.tenantName, discovery.tenantId)
            InfoRow("Server", discovery.serverUrl ?: "Unknown")
            discovery.domain?.let { InfoRow("Domain", it) }
            InfoRow("Mode", EnrollUriSummary.modeLabel(selectedMode))
        }
        if (discovery.email != null) Text("Email: " + discovery.email, style = MaterialTheme.typography.bodyMedium)
        else if (fixedMode == null) EmailField(email, onEmailChange)
        if (fixedMode == null) {
            Text("How will this device be used?", style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
            ModeOptions(availableModes, selectedMode, { selectedMode = it }, spaced = false)
        }
        snapshot.lastError?.let { code -> ErrorBanner(code, snapshot.lastErrorDetail) }
        ActionButton("Continue to sign in", { onConfirm(confirmEmail, selectedMode) }, enabled = fixedMode != null || confirmEmail.isNotBlank())
        Text("Nothing changes until you approve the connection after signing in.", style = MaterialTheme.typography.bodySmall)
    }
}
@Composable private fun EnrollmentScreen(snapshot: Snapshot, enrollment: EnrollmentUi, onCallback: (String) -> Unit) {
    val authUrl = enrollment.authorizationUrl?.takeIf { it.startsWith("https://") }
    val context = LocalContext.current
    var callbackSent by remember(authUrl) { mutableStateOf(false) }
    val deliverCallback: (String) -> Unit = { url -> if (!callbackSent && EnrollUriInspector.isCallbackUri(url)) { callbackSent = true; onCallback(url) } }
    Column(Modifier.fillMaxSize().padding(20.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text("Approve enrollment", style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold)
        Text(enrollment.status ?: "Waiting for approval in the sign-in flow.", style = MaterialTheme.typography.bodyMedium)
        enrollment.error?.let { ErrorBanner(it) }
        snapshot.lastError?.let { ErrorBanner(it, snapshot.lastErrorDetail) }
        if (authUrl != null) {
            AndroidView(modifier = Modifier.fillMaxWidth().weight(1f), factory = { webContext -> webView(webContext, deliverCallback) }, update = { webView -> if (webView.tag != authUrl) { webView.tag = authUrl; webView.loadUrl(authUrl) } },)
            ActionButton("Open in browser", { openAuthorizationInBrowser(context, authUrl) }, outlined = true)
            Text("If the embedded page is blocked, continue in your browser. The browser will return to Mattrax after approval.", style = MaterialTheme.typography.bodySmall)
        } else {
            Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(vertical = 16.dp)) {
                CircularProgressIndicator(modifier = Modifier.size(28.dp))
                Spacer(Modifier.width(12.dp))
                Text("Preparing authorization...", style = MaterialTheme.typography.bodyMedium)
            }
            if (enrollment.authorizationUrl != null) ErrorBanner("invalid_url", "The authorization URL is not an HTTPS address.")
        }
    }
}
private fun webView(context: Context, deliverCallback: (String) -> Unit): WebView = WebView(context).apply {
    settings.javaScriptEnabled = true
    settings.domStorageEnabled = true
    settings.allowFileAccess = false
    settings.allowContentAccess = false
    settings.mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
    settings.javaScriptCanOpenWindowsAutomatically = false
    webViewClient = object : WebViewClient() {
        override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
            val url = request.url.toString()
            if (!EnrollUriInspector.isCallbackUri(url)) return false
            deliverCallback(url)
            return true
        }
        override fun onPageStarted(view: WebView, url: String, favicon: Bitmap?) {
            if (EnrollUriInspector.isCallbackUri(url)) { view.stopLoading(); deliverCallback(url) }
        }
    }
    tag = ""
}
private fun openAuthorizationInBrowser(context: Context, url: String) {
    val uri = Uri.parse(url)
    runCatching { CustomTabsIntent.Builder().setShowTitle(true).build().launchUrl(context, uri) }.onFailure {
        runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, uri).apply { addCategory(Intent.CATEGORY_BROWSABLE); addFlags(Intent.FLAG_ACTIVITY_NEW_TASK) }) }
    }
}
@Composable private fun EnrolledScreen(snapshot: Snapshot, onSyncNow: () -> Unit, onUnenroll: () -> Unit) {
    var showUnenrollConfirm by remember { mutableStateOf(false) }
    val declarations = snapshot.declarations.ifEmpty { snapshot.desired }
    ScrollScreen {
        Text("Device enrolled", style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold)
        snapshot.lastError?.let { ErrorBanner(it, snapshot.lastErrorDetail) }
        NotificationPermissionCard()
        SectionCard {
            InfoRow("Server", snapshot.serverUrl ?: "Unknown")
            TenantInfo(snapshot.tenantName, snapshot.tenantId)
            InfoRow("Device ID", snapshot.deviceId ?: "Unknown")
            InfoRow("Mode", snapshot.mode?.let { EnrollUriSummary.modeLabel(it) } ?: "Unknown")
            InfoRow("Last sync", snapshot.lastSyncAt ?: "Never")
            if (snapshot.syncInProgress) InfoRow("Sync status", "Syncing...")
        }
        snapshot.certificate?.let { certificate -> SectionCard {
                Text("Device certificate", style = MaterialTheme.typography.titleSmall)
                InfoRow("Key alias", certificate.alias ?: "Unknown")
                InfoRow("Backing", certificate.backing ?: "Unknown")
                InfoRow("Expires", certificate.expiresAt ?: "Unknown")
            }
        }
        Text("Declarations (" + declarations.size + ")", style = MaterialTheme.typography.titleSmall)
        if (declarations.isEmpty()) {
            Text("No declarations have been received yet.", style = MaterialTheme.typography.bodyMedium)
        } else {
            Card(modifier = Modifier.fillMaxWidth()) {
                Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    for ((index, declaration) in declarations.withIndex()) {
                        if (index > 0) HorizontalDivider()
                        DeclarationRow(declaration)
                    }
                }
            }
        }
        ActionButton(if (snapshot.syncInProgress) "Syncing..." else "Sync now", onSyncNow, !snapshot.syncInProgress)
        ActionButton("Unenroll", { if (snapshot.userUnenrollAllowed) showUnenrollConfirm = true }, snapshot.userUnenrollAllowed, outlined = true)
        if (!snapshot.userUnenrollAllowed) {
            Text("Unenroll is disabled by your administrator. Only the server can unenroll this device.", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
        }
    }
    if (showUnenrollConfirm) {
        AlertDialog(onDismissRequest = { showUnenrollConfirm = false }, title = { Text("Unenroll this device?") }, text = { Text("Mattrax will release managed settings and remove this device from management. Your organisation will need to enroll it again to manage it.") },
            confirmButton = { TextButton(onClick = { showUnenrollConfirm = false; onUnenroll() }) { Text("Unenroll") } }, dismissButton = { TextButton(onClick = { showUnenrollConfirm = false }) { Text("Cancel") } },)
    }
}
@Composable private fun NotificationPermissionCard() {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return
    val context = LocalContext.current
    val lifecycleOwner = LocalLifecycleOwner.current
    var granted by remember { mutableStateOf(NotificationAdapter.canPostNotifications(context)) }
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted = it }
    DisposableEffect(lifecycleOwner) {
        val observer = LifecycleEventObserver { _, event -> if (event == Lifecycle.Event.ON_RESUME) granted = NotificationAdapter.canPostNotifications(context) }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose { lifecycleOwner.lifecycle.removeObserver(observer) }
    }
    if (granted) return
    SectionCard {
        Text("Turn on notifications", style = MaterialTheme.typography.titleSmall)
        Text("Mattrax shows its ongoing device management status and messages from your administrator as notifications. " + "You can change this later in Android settings.", style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        ActionButton("Allow notifications", { launcher.launch(Manifest.permission.POST_NOTIFICATIONS) })
    }
}
@Composable private fun DeclarationRow(declaration: DeclarationUi) {
    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(10.dp).background(stateColor(declaration.state), RoundedCornerShape(5.dp)))
            Spacer(Modifier.width(8.dp))
            Text(declaration.id, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f))
            Spacer(Modifier.width(8.dp))
            Text(declaration.state, style = MaterialTheme.typography.labelMedium)
        }
        if (!declaration.error.isNullOrBlank()) ErrorBanner(declaration.error, compact = true, modifier = Modifier.padding(top = 4.dp))
    }
}
private fun stateColor(state: String): Color = when (state) {
    "applied" -> Color(0xFF2E7D32); "active" -> Color(0xFF1565C0); "inactive", "released" -> Color(0xFF757575)
    "failed" -> Color(0xFFBA1A1A); "unsupported" -> Color(0xFFB26A00); else -> Color(0xFF757575)
}
@Composable private fun InfoRow(label: String, value: String) {
    Row {
        Text(label, style = MaterialTheme.typography.bodySmall, modifier = Modifier.width(96.dp))
        Text(value, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f))
    }
}
@Composable private fun ErrorBanner(code: String?, detail: String? = null, compact: Boolean = false, modifier: Modifier = Modifier) {
    val copy = UserErrors.describe(code, detail) ?: return
    Surface(modifier = modifier.fillMaxWidth(), shape = RoundedCornerShape(if (compact) 10.dp else 14.dp), color = MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.55f), border = BorderStroke(1.dp, MaterialTheme.colorScheme.error.copy(alpha = 0.25f)),) {
        if (compact) {
            Column(Modifier.padding(horizontal = 10.dp, vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) { ErrorBannerText(copy, compact = true) }
        } else {
            Row(Modifier.padding(horizontal = 14.dp, vertical = 12.dp), verticalAlignment = Alignment.Top) {
                Box(modifier = Modifier.padding(top = 1.dp).size(24.dp).clip(CircleShape).background(MaterialTheme.colorScheme.error), contentAlignment = Alignment.Center) {
                    Text("!", style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.Bold, color = MaterialTheme.colorScheme.onError)
                }
                Spacer(Modifier.width(12.dp))
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) { ErrorBannerText(copy, compact = false) }
            }
        }
    }
}
@Composable private fun ErrorBannerText(copy: UserErrorCopy, compact: Boolean) {
    Text(copy.title, style = if (compact) MaterialTheme.typography.bodySmall else MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onErrorContainer)
    Text(copy.message, style = if (compact) MaterialTheme.typography.labelSmall else MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onErrorContainer)
}
@Composable private fun PendingLinkDialog(link: PendingLink, onConfirm: () -> Unit, onDismiss: () -> Unit) {
    AlertDialog(onDismissRequest = onDismiss, title = { Text("Confirm enrollment link") }, text = {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(link.summary.display, style = MaterialTheme.typography.bodyMedium)
                link.summary.server?.let { Text("Server: " + it) }
                link.summary.email?.let { Text("Email: " + it) }
                link.summary.mode?.let { Text("Mode: " + EnrollUriSummary.modeLabel(it)) }
                if (link.summary.kind == EnrollUriSummary.Kind.TOKEN) {
                    Text("This link contains a one-time administrator enrollment token. It will not be shown or logged.", style = MaterialTheme.typography.bodySmall)
                }
                link.summary.reason?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error) }
                Text("Only continue if you trust this link and the server it names.", style = MaterialTheme.typography.bodySmall)
            }
        }, confirmButton = { TextButton(onClick = onConfirm) { Text("Continue") } }, dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },)
}
object Engine {
    init { try { System.loadLibrary("android_dm_jni") } catch (_: Throwable) {
    } }
    external fun nativeStart(dataDir: String): Int
    external fun nativeStop(): Int
    external fun nativeSubmitIntent(intentJson: String): String
    external fun nativeSnapshot(): String
    external fun nativeOnEvent(eventJson: String): Int
}
object AppContext {
    @Volatile private var applicationContext: Context? = null
    fun init(context: Context) { applicationContext = context.applicationContext }
    fun require(): Context = applicationContext ?: throw IllegalStateException("Mattrax application context is not initialised")
}
class MdmApplication : Application() {
    override fun onCreate() { super.onCreate(); AppContext.init(this); NotificationAdapter.ensureChannels(this) }
}
object EngineHost {
    private val lock = Any()
    @Volatile private var started: Boolean = false
    fun ensureStarted(context: Context): Boolean = synchronized(lock) {
        if (started) return true
        started = try { Engine.nativeStart(context.filesDir.absolutePath) == 0 } catch (_: Throwable) { false }
        started
    }
    fun snapshot(context: Context): String = if (ensureStarted(context)) readSnapshot() else emptySnapshot("engine_unavailable")
    fun submitIntent(context: Context, intentJson: String): String {
        if (!ensureStarted(context)) return emptySnapshot("engine_unavailable")
        return try { Engine.nativeSubmitIntent(intentJson).ifBlank { readSnapshot() } } catch (_: Throwable) { readSnapshot() }
    }
    fun onEvent(context: Context, kind: String, packageName: String? = null): Int {
        if (!ensureStarted(context)) return -1
        val json = JSONObject().put("kind", kind)
        if (packageName != null) json.put("package", packageName)
        return try { Engine.nativeOnEvent(json.toString()) } catch (_: Throwable) { -1 }
    }
    private fun readSnapshot(): String = try { Engine.nativeSnapshot().ifBlank { emptySnapshot("engine_unavailable") } } catch (_: Throwable) { emptySnapshot("engine_unavailable") }
    fun emptySnapshot(error: String?): String = JSONObject().put("enrolled", false).put("last_error", error ?: JSONObject.NULL).toString()
}
class MdmService : Service() {
    private var networkCallback: ConnectivityManager.NetworkCallback? = null
    private var packageReceiver: BroadcastReceiver? = null
    private var profileReceiver: BroadcastReceiver? = null
    override fun onCreate() {
        super.onCreate()
        AppContext.init(applicationContext)
        NotificationAdapter.ensureChannels(this)
        startForeground(NOTIFICATION_ID, NotificationAdapter.buildServiceNotification(this), ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
        EngineHost.ensureStarted(applicationContext)
        ScheduleAdapter.ensureDefaultPeriodicSync(applicationContext)
        registerOsReceivers()
    }
    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        EngineHost.ensureStarted(applicationContext)
        when (intent?.action) {
            ACTION_EVENT -> intent.getStringExtra(EXTRA_EVENT_KIND)?.takeIf { it.isNotBlank() }?.let {
                EngineHost.onEvent(applicationContext, it, intent.getStringExtra(EXTRA_PACKAGE))
            }
            ACTION_INTENT -> intent.getStringExtra(EXTRA_INTENT_JSON)?.takeIf { it.isNotBlank() }?.let {
                EngineHost.submitIntent(applicationContext, it)
            }
        }
        return START_STICKY
    }
    override fun onBind(intent: Intent?): IBinder? = null
    override fun onDestroy() {
        safely { networkCallback?.let { getSystemService(ConnectivityManager::class.java)?.unregisterNetworkCallback(it) } }
        safely { packageReceiver?.let { unregisterReceiver(it) } }
        safely { profileReceiver?.let { unregisterReceiver(it) } }
        super.onDestroy()
    }
    private fun registerOsReceivers() {
        val connectivity = getSystemService(ConnectivityManager::class.java)
        if (connectivity != null) {
            val callback = object : ConnectivityManager.NetworkCallback() {
                override fun onAvailable(network: Network) = notifyNetworkChanged()
                override fun onLost(network: Network) = notifyNetworkChanged()
                override fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) = notifyNetworkChanged()
                private fun notifyNetworkChanged() { EngineHost.onEvent(applicationContext, "network_changed") }
            }
            safely { connectivity.registerDefaultNetworkCallback(callback); networkCallback = callback }
        }
        packageReceiver = registerOsReceiver(Intent.ACTION_PACKAGE_ADDED, Intent.ACTION_PACKAGE_REMOVED, Intent.ACTION_PACKAGE_REPLACED, Intent.ACTION_PACKAGE_CHANGED, configure = { addDataScheme("package") },
        ) { EngineHost.onEvent(applicationContext, "package_changed", it.data?.schemeSpecificPart) }
        profileReceiver = registerOsReceiver(Intent.ACTION_MANAGED_PROFILE_ADDED, Intent.ACTION_MANAGED_PROFILE_REMOVED, Intent.ACTION_MANAGED_PROFILE_AVAILABLE, Intent.ACTION_MANAGED_PROFILE_UNAVAILABLE, Intent.ACTION_PROFILE_ADDED, Intent.ACTION_PROFILE_REMOVED,
            "android.intent.action.USER_ADDED", "android.intent.action.USER_REMOVED",) { EngineHost.onEvent(applicationContext, "profile_changed") }
    }
    private fun registerOsReceiver(vararg actions: String, configure: IntentFilter.() -> Unit = {}, onReceive: (Intent) -> Unit): BroadcastReceiver? {
        val filter = IntentFilter().apply { for (action in actions) addAction(action); configure() }
        val receiver = object : BroadcastReceiver() { override fun onReceive(context: Context, intent: Intent) = onReceive(intent) }
        return try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED)
            else { @Suppress("DEPRECATION") registerReceiver(receiver, filter) }
            receiver
        } catch (_: Throwable) { null }
    }
    private inline fun safely(block: () -> Unit) { try { block() } catch (_: Throwable) {} }
    companion object {
        private const val NOTIFICATION_ID = 0x4d44
        private const val ACTION_EVENT = "app.mattrax.android.action.EVENT"
        private const val ACTION_INTENT = "app.mattrax.android.action.INTENT"
        private const val EXTRA_EVENT_KIND = "event_kind"
        private const val EXTRA_PACKAGE = "package"
        private const val EXTRA_INTENT_JSON = "intent_json"
        private fun send(context: Context, action: String?, configure: Intent.() -> Unit = {}): Boolean = try {
            context.startForegroundService(Intent(context, MdmService::class.java).also {
                if (action != null) it.action = action
                it.configure()
            })
            true
        } catch (_: Throwable) { false }
        fun start(context: Context) { if (!send(context, null)) EngineHost.ensureStarted(context) }
        fun dispatchEvent(context: Context, kind: String, packageName: String? = null) {
            val sent = send(context, ACTION_EVENT) { putExtra(EXTRA_EVENT_KIND, kind); if (packageName != null) putExtra(EXTRA_PACKAGE, packageName) }
            if (!sent) EngineHost.onEvent(context, kind, packageName)
        }
        fun submitIntent(context: Context, intentJson: String) {
            val sent = send(context, ACTION_INTENT) { putExtra(EXTRA_INTENT_JSON, intentJson) }
            if (!sent) EngineHost.submitIntent(context, intentJson)
        }
    }
}
data class PendingLink(val rawUri: String, val summary: EnrollUriSummary)
class MdmViewModel(application: Application) : AndroidViewModel(application) {
    var snapshot by mutableStateOf(SnapshotParser.parse(EngineHost.snapshot(application))); private set
    var pendingLink by mutableStateOf<PendingLink?>(null); private set
    var busy by mutableStateOf(false); private set
    private var screenOpenedSubmitted = false
    private val submitMutex = Mutex()
    fun refresh() {
        if (!busy) snapshot = try { SnapshotParser.parse(EngineHost.snapshot(getApplication())) } catch (_: Throwable) { snapshot }
    }
    private fun submit(intentJson: String) {
        if (busy) return
        busy = true
        viewModelScope.launch {
            try {
                val result = submitMutex.withLock { withContext(Dispatchers.IO) { EngineHost.submitIntent(getApplication(), intentJson) } }
                snapshot = SnapshotParser.parse(result)
            } catch (_: Throwable) { snapshot = Snapshot(lastError = "engine_unavailable") }
            finally { busy = false }
        }
    }
    fun onScreenOpened() {
        if (screenOpenedSubmitted) return
        screenOpenedSubmitted = true
        submit(EnrollmentIntents.screenOpened())
    }
    fun submitEnrollEmail(email: String, mode: String) = submit(EnrollmentIntents.enrollEmail(email.trim(), mode))
    fun submitSyncNow() = submit(EnrollmentIntents.syncNow())
    fun submitUnenroll() = submit(EnrollmentIntents.unenroll())
    fun submitEnrollUri(rawUri: String) = submit(EnrollmentIntents.enrollUri(rawUri))
    fun submitEnrollCallback(rawUri: String) = submit(EnrollmentIntents.enrollCallback(rawUri))
    fun submitProvisioning(extras: Map<String, String>) { if (extras.isNotEmpty()) submit(EnrollmentIntents.enrollProvisioning(extras)) }
    fun proposeLink(rawUri: String, summary: EnrollUriSummary) { pendingLink = PendingLink(rawUri, summary) }
    fun confirmPendingLink() { val link = pendingLink ?: return; pendingLink = null; submitEnrollUri(link.rawUri) }
    fun dismissPendingLink() { pendingLink = null }
}
class MainActivity : ComponentActivity() {
    private lateinit var model: MdmViewModel
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge(statusBarStyle = SystemBarStyle.auto(android.graphics.Color.TRANSPARENT, android.graphics.Color.TRANSPARENT))
        AppContext.init(applicationContext)
        NotificationAdapter.ensureChannels(this)
        model = ViewModelProvider(this)[MdmViewModel::class.java]
        MdmService.start(this)
        processIntent(intent)
        setContent { MattraxTheme { MdmApp(model) } }
    }
    override fun onNewIntent(intent: Intent) { super.onNewIntent(intent); setIntent(intent); processIntent(intent) }
    override fun onResume() { super.onResume(); if (::model.isInitialized) model.refresh() }
    private fun processIntent(intent: Intent?) {
        if (intent == null) return
        val extras = ProvisioningIntentExtractor.extract(intent)
        if (extras.isNotEmpty()) model.submitProvisioning(extras)
        val data = intent.data ?: return
        if (!data.scheme.equals("mattrax", ignoreCase = true)) return
        val raw = data.toString(); val summary = EnrollUriInspector.inspect(raw)
        when (summary.kind) {
            EnrollUriSummary.Kind.CALLBACK -> model.submitEnrollCallback(raw)
            EnrollUriSummary.Kind.TOKEN, EnrollUriSummary.Kind.EMAIL -> model.proposeLink(raw, summary)
            EnrollUriSummary.Kind.BARE, EnrollUriSummary.Kind.INVALID -> model.submitEnrollUri(raw)
        }
    }
}
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        when (intent.action) {
            Intent.ACTION_BOOT_COMPLETED, "android.intent.action.QUICKBOOT_POWERON" -> MdmService.dispatchEvent(context, "boot_completed")
            Intent.ACTION_MY_PACKAGE_REPLACED -> MdmService.dispatchEvent(context, "package_changed", context.packageName)
        }
    }
}
class MdmDeviceAdminReceiver : DeviceAdminReceiver() {
    override fun onEnabled(context: Context, intent: Intent) = MdmService.start(context)
    override fun onDisabled(context: Context, intent: Intent) { EngineHost.onEvent(context, "profile_changed") }
    override fun onProfileProvisioningComplete(context: Context, intent: Intent) {
        val extras = ProvisioningIntentExtractor.extract(intent)
        if (extras.isNotEmpty()) MdmService.submitIntent(context, EnrollmentIntents.enrollProvisioning(extras))
        MdmService.dispatchEvent(context, "profile_changed")
    }
}
class InstallResultReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != PackageInstallerAdapter.ACTION_INSTALL_STATUS) return
        val status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)
        if (status == PackageInstaller.STATUS_PENDING_USER_ACTION) {
            @Suppress("DEPRECATION") val confirmIntent = intent.getParcelableExtra<Intent>(Intent.EXTRA_INTENT) ?: return
            try { confirmIntent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK); context.startActivity(confirmIntent) } catch (_: Throwable) {}
            return
        }
        if (status == PackageInstaller.STATUS_SUCCESS) {
            val packageName = intent.getStringExtra(PackageInstallerAdapter.EXTRA_PACKAGE_NAME)
            EngineHost.onEvent(context, "package_changed", packageName?.ifBlank { null })
        }
    }
}
