package app.mattrax.mdm

import android.content.Context
import org.json.JSONObject

/**
 * Small lifecycle wrapper around [Engine]. The Rust runtime is started once
 * per process; every caller (activity, service, receivers, WorkManager jobs)
 * goes through here.
 */
object EngineHost {
    private val lock = Any()

    @Volatile
    private var started: Boolean = false

    fun ensureStarted(context: Context): Boolean = synchronized(lock) {
        if (started) return true
        started = try {
            Engine.nativeStart(context.filesDir.absolutePath) == 0
        } catch (_: Throwable) {
            false
        }
        started
    }

    fun stop(): Int = synchronized(lock) {
        if (!started) return 0
        val result = try { Engine.nativeStop() } catch (_: Throwable) { -1 }
        started = false
        result
    }

    fun snapshot(context: Context): String {
        if (!ensureStarted(context)) return emptySnapshot("engine_unavailable")
        return try {
            Engine.nativeSnapshot().ifBlank { emptySnapshot("engine_unavailable") }
        } catch (_: Throwable) {
            emptySnapshot("engine_unavailable")
        }
    }

    fun submitIntent(context: Context, intentJson: String): String {
        if (!ensureStarted(context)) return emptySnapshot("engine_unavailable")
        return try {
            Engine.nativeSubmitIntent(intentJson).ifBlank { snapshot(context) }
        } catch (_: Throwable) {
            try {
                Engine.nativeSnapshot().ifBlank { emptySnapshot("engine_unavailable") }
            } catch (_: Throwable) {
                emptySnapshot("engine_unavailable")
            }
        }
    }

    fun onEvent(context: Context, kind: String, packageName: String? = null): Int {
        if (!ensureStarted(context)) return -1
        val json = JSONObject().put("kind", kind)
        if (packageName != null) json.put("package", packageName)
        return try {
            Engine.nativeOnEvent(json.toString())
        } catch (_: Throwable) {
            -1
        }
    }

    fun emptySnapshot(error: String?): String =
        JSONObject().put("enrolled", false).put("last_error", error ?: JSONObject.NULL).toString()
}
