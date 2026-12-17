package app.mattrax.mdm

import android.content.Context
import android.content.pm.PackageManager
import android.content.pm.PackageInstaller
import android.os.Build
import org.json.JSONArray
import org.json.JSONObject

/**
 * Static methods called by the Rust engine over JNI. Each method is short and
 * never calls back into the engine. Signatures and JSON shapes are fixed by
 * docs/android-dm-bridge.md.
 */
object PlatformBridge {
    @JvmStatic
    fun keystoreGenerate(alias: String, preferStrongBox: Boolean): String {
        val generated = KeystoreAdapter.generate(AppContext.require(), alias, preferStrongBox)
        return JSONObject()
            .put("public_key_der_b64", generated.publicKeyDerB64)
            .put("backing", generated.backing)
            .toString()
    }

    @JvmStatic
    fun keystoreSign(alias: String, dataB64: String, algorithm: String): String =
        KeystoreAdapter.sign(alias, dataB64, algorithm)

    @JvmStatic
    fun keystorePublicKey(alias: String): String =
        KeystoreAdapter.publicKey(AppContext.require(), alias)

    @JvmStatic
    fun keystoreBacking(alias: String): String =
        KeystoreAdapter.backing(AppContext.require(), alias)

    @JvmStatic
    fun keystoreDelete(alias: String) {
        KeystoreAdapter.delete(AppContext.require(), alias)
    }

    @JvmStatic
    fun managementRole(): String = ManagementRole.resolve(AppContext.require())

    @JvmStatic
    fun deviceInfo(): String {
        val context = AppContext.require()
        val packageManager = context.packageManager
        val capabilities = JSONArray()
        if (isPackageInstalled(packageManager, "com.google.android.gms")) {
            capabilities.put("play_services")
        }
        if (isPackageInstalled(packageManager, "com.android.vending")) {
            capabilities.put("play_store")
        }
        if (hasStrongBox(packageManager)) {
            capabilities.put("strongbox")
        }
        if (context.getSystemService(PackageInstaller::class.java) != null) {
            capabilities.put("package_installer")
        }
        return JSONObject()
            .put("sdk_int", Build.VERSION.SDK_INT)
            .put("os_version", Build.VERSION.RELEASE)
            .put("manufacturer", Build.MANUFACTURER)
            .put("model", Build.MODEL)
            .put("management_mode", managementRole())
            .put("capabilities", capabilities)
            .put("key_backing", KeystoreAdapter.currentBackingOrNull() ?: "software")
            .toString()
    }

    @JvmStatic
    fun dpmApply(commandJson: String): String =
        try {
            DpmAdapter.apply(commandJson)
        } catch (_: Throwable) {
            errorJson("internal_error", "DPM apply failed")
        }

    @JvmStatic
    fun dpmRelease(commandJson: String): String =
        try {
            DpmAdapter.release(commandJson)
        } catch (_: Throwable) {
            errorJson("internal_error", "DPM release failed")
        }

    @JvmStatic
    fun schedule(workJson: String) {
        try {
            ScheduleAdapter.schedule(AppContext.require(), workJson)
        } catch (_: Throwable) {
            // Scheduling is best effort from Kotlin; Rust still owns timers.
        }
    }

    @JvmStatic
    fun notify(notificationJson: String) {
        try {
            NotificationAdapter.notifyFromJson(AppContext.require(), notificationJson)
        } catch (_: Throwable) {
            // Notification failures must not crash the Rust platform thread.
        }
    }

    @JvmStatic
    fun dnsLookup(name: String): String =
        NetworkAdapter.dnsLookup(AppContext.require(), name)

    @JvmStatic
    fun networkState(): String = NetworkAdapter.networkState(AppContext.require())

    @JvmStatic
    fun startProvisioning(json: String): String =
        ProvisioningAdapter.startProvisioning(AppContext.require(), json)

    @JvmStatic
    fun googleAdapter(json: String): String =
        GoogleAdapter.handle(AppContext.require(), json)

    @JvmStatic
    fun installPackage(json: String): String =
        PackageInstallerAdapter.install(AppContext.require(), json)

    internal fun isPackageInstalled(packageManager: PackageManager, packageName: String): Boolean =
        try {
            packageManager.getPackageInfo(packageName, 0)
            true
        } catch (_: PackageManager.NameNotFoundException) {
            false
        }

    internal fun hasStrongBox(packageManager: PackageManager): Boolean =
        Build.VERSION.SDK_INT >= Build.VERSION_CODES.P &&
            packageManager.hasSystemFeature(PackageManager.FEATURE_STRONGBOX_KEYSTORE)

    private fun errorJson(code: String, message: String): String =
        JSONObject()
            .put("ok", false)
            .put("code", code)
            .put("message", message)
            .toString()
}
