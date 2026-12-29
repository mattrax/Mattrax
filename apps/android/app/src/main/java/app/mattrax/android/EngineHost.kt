package app.mattrax.android

import android.app.Application
import android.content.Context
import org.json.JSONObject

/** JNI surface implemented by crates/protocols/android-dm-jni. All state lives in the Rust engine. */
object Engine {
    init {
        try { System.loadLibrary("android_dm_jni") } catch (_: Throwable) {
            // A build without the native library still starts so the UI can show engine_unavailable.
        }
    }
    external fun nativeStart(dataDir: String): Int
    external fun nativeStop(): Int
    external fun nativeSubmitIntent(intentJson: String): String
    external fun nativeSnapshot(): String
    external fun nativeOnEvent(eventJson: String): Int
    external fun nativeInspectEnrollUri(uri: String): String
}

/** Process-wide application context holder used by the JNI platform bridge. */
object AppContext {
    @Volatile private var applicationContext: Context? = null
    fun init(context: Context) { applicationContext = context.applicationContext }
    fun require(): Context =
        applicationContext ?: throw IllegalStateException("Mattrax application context is not initialised")
}

class MdmApplication : Application() {
    override fun onCreate() {
        super.onCreate()
        AppContext.init(this)
        NotificationAdapter.ensureChannels(this)
    }
}

/** Lifecycle wrapper around [Engine], started once per process. */
object EngineHost {
    private val lock = Any()
    @Volatile private var started: Boolean = false

    fun ensureStarted(context: Context): Boolean = synchronized(lock) {
        if (started) return true
        started = try { Engine.nativeStart(context.filesDir.absolutePath) == 0 } catch (_: Throwable) { false }
        started
    }

    fun snapshot(context: Context): String =
        if (ensureStarted(context)) readSnapshot() else emptySnapshot("engine_unavailable")

    fun submitIntent(context: Context, intentJson: String): String {
        if (!ensureStarted(context)) return emptySnapshot("engine_unavailable")
        return try {
            Engine.nativeSubmitIntent(intentJson).ifBlank { readSnapshot() }
        } catch (_: Throwable) {
            readSnapshot()
        }
    }

    fun onEvent(context: Context, kind: String, packageName: String? = null): Int {
        if (!ensureStarted(context)) return -1
        val json = JSONObject().put("kind", kind)
        if (packageName != null) json.put("package", packageName)
        return try { Engine.nativeOnEvent(json.toString()) } catch (_: Throwable) { -1 }
    }

    fun inspectEnrollUri(uri: String): EnrollUriSummary = try {
        EnrollUriSummary.fromJson(Engine.nativeInspectEnrollUri(uri))
    } catch (_: Throwable) {
        EnrollUriSummary(EnrollUriSummary.Kind.INVALID, reason = "engine_unavailable")
    }

    fun isEnrollCallback(uri: String): Boolean = inspectEnrollUri(uri).kind == EnrollUriSummary.Kind.CALLBACK

    private fun readSnapshot(): String =
        try { Engine.nativeSnapshot().ifBlank { emptySnapshot("engine_unavailable") } }
        catch (_: Throwable) { emptySnapshot("engine_unavailable") }

    fun emptySnapshot(error: String?): String =
        JSONObject()
            .put("state", "unenrolled")
            .put("common", JSONObject().put("last_error", error ?: JSONObject.NULL))
            .toString()
}
