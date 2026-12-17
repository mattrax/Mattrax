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

    fun ensureStarted(context: Context): Boolean {
        synchronized(lock) {
            if (started) return true
            return try {
                val result = Engine.nativeStart(context.filesDir.absolutePath)
                if (result == 0) {
                    started = true
                    true
                } else {
                    false
                }
            } catch (_: Throwable) {
                false
            }
        }
    }

    fun stop(): Int {
        synchronized(lock) {
            if (!started) return 0
            val result = try {
                Engine.nativeStop()
            } catch (_: Throwable) {
                -1
            }
            started = false
            return result
        }
    }

    fun snapshot(context: Context): String {
        if (!ensureStarted(context)) return emptySnapshot("engine_unavailable")
        return try {
            val snapshot = Engine.nativeSnapshot()
            if (snapshot.isBlank()) emptySnapshot("engine_unavailable") else snapshot
        } catch (_: Throwable) {
            emptySnapshot("engine_unavailable")
        }
    }

    fun submitIntent(context: Context, intentJson: String): String {
        if (!ensureStarted(context)) return emptySnapshot("engine_unavailable")
        return try {
            val snapshot = Engine.nativeSubmitIntent(intentJson)
            if (snapshot.isBlank()) snapshot(context) else snapshot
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
        JSONObject()
            .put("enrolled", false)
            .put("server_url", JSONObject.NULL)
            .put("tenant_name", JSONObject.NULL)
            .put("tenant_id", JSONObject.NULL)
            .put("device_id", JSONObject.NULL)
            .put("mode", JSONObject.NULL)
            .put("last_sync_at", JSONObject.NULL)
            .put("last_error", error ?: JSONObject.NULL)
            .put("sync_in_progress", false)
            .put("user_unenroll_allowed", false)
            .put("desired", org.json.JSONArray())
            .put("declarations", org.json.JSONArray())
            .put("certificate", JSONObject.NULL)
            .put("discovery", JSONObject.NULL)
            .put("enrollment_in_progress", JSONObject.NULL)
            .toString()
}
