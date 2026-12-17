package app.mattrax.mdm

/**
 * JNI surface implemented by crates/android-dm-jni.
 *
 * All state lives in the Rust engine. Kotlin calls these methods and renders
 * the snapshot JSON; it never maintains a second management model.
 */
object Engine {
    init {
        try {
            System.loadLibrary("android_dm_jni")
        } catch (_: Throwable) {
            // A build without the native library still starts so the UI can
            // surface an explicit engine_unavailable error instead of crashing.
        }
    }

    external fun nativeStart(dataDir: String): Int
    external fun nativeStop(): Int
    external fun nativeSubmitIntent(intentJson: String): String
    external fun nativeSnapshot(): String
    external fun nativeOnEvent(eventJson: String): Int
}
