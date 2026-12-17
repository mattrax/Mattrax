package app.mattrax.mdm

import android.content.Context

/**
 * Platform-side memory of the concrete Android objects a DPM command created
 * (for example CA certificates, delegated packages or suspended apps) so a
 * release command can undo exactly those effects. This is not engine policy
 * state; it only records how to reverse already-issued DPM calls.
 */
class EffectLedger(context: Context) {
    private val prefs = context.applicationContext.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    fun get(key: String): String? = prefs.getString(key, null)

    fun put(key: String, value: String) {
        prefs.edit().putString(key, value).apply()
    }

    fun remove(key: String) {
        prefs.edit().remove(key).apply()
    }

    companion object {
        private const val PREFS = "dpm_effect_ledger"
        fun key(scope: String, setting: String): String = scope + ":" + setting
    }
}
