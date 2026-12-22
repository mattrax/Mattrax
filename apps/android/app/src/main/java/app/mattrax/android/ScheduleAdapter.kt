package app.mattrax.android

import android.content.Context
import androidx.work.*
import java.util.concurrent.TimeUnit

object ScheduleAdapter {
    private const val UNIQUE_PERIODIC_SYNC = "mattrax-periodic-sync"

    fun schedule(context: Context, workJson: String) {
        val request = parseJsonObject(workJson) ?: return
        when (request.optString("kind", "")) {
            "periodic_sync" -> schedulePeriodicSync(context, request.optLong("interval_minutes", 60L))
        }
    }

    fun schedulePeriodicSync(context: Context, intervalMinutes: Long) =
        enqueuePeriodicSync(context, intervalMinutes.coerceAtLeast(15L), ExistingPeriodicWorkPolicy.UPDATE)

    fun ensureDefaultPeriodicSync(context: Context) =
        enqueuePeriodicSync(context, 60L, ExistingPeriodicWorkPolicy.KEEP)

    private fun enqueuePeriodicSync(context: Context, minutes: Long, policy: ExistingPeriodicWorkPolicy) {
        try {
            val request = PeriodicWorkRequest.Builder(PeriodicSyncWorker::class.java, minutes, TimeUnit.MINUTES).build()
            WorkManager.getInstance(context.applicationContext).enqueueUniquePeriodicWork(UNIQUE_PERIODIC_SYNC, policy, request)
        } catch (_: Throwable) {
            // WorkManager may not be available in a unit-test or stripped process.
        }
    }
}

class PeriodicSyncWorker(context: Context, params: WorkerParameters) : Worker(context, params) {
    override fun doWork(): Result = tick(applicationContext, "periodic_tick")
}

private fun tick(app: Context, kind: String): ListenableWorker.Result {
    MdmService.start(app)
    EngineHost.onEvent(app, kind)
    return ListenableWorker.Result.success()
}
