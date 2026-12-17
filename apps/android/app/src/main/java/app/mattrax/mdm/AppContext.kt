package app.mattrax.mdm

import android.content.Context

/** Process-wide application context holder used by the JNI platform bridge. */
object AppContext {
    @Volatile
    private var applicationContext: Context? = null

    fun init(context: Context) {
        applicationContext = context.applicationContext
    }

    fun require(): Context =
        applicationContext ?: throw IllegalStateException("Mattrax application context is not initialised")

    fun getOrNull(): Context? = applicationContext
}
