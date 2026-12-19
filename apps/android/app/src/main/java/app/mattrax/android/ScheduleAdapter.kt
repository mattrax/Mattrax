package app.mattrax.android

import android.content.Context
import androidx.work.*
import java.time.Duration
import java.time.Instant
import java.time.OffsetDateTime
import java.util.concurrent.TimeUnit

object ScheduleAdapter {
    private const val UNIQUE_PERIODIC_SYNC = "mattrax-periodic-sync"
    private const val UNIQUE_CERTIFICATE_TICK = "mattrax-certificate-tick"

    fun schedule(context: Context, workJson: String) {
        val request = parseJsonObject(workJson) ?: return
        when (request.optString("kind", "")) {
            "periodic_sync" -> schedulePeriodicSync(context, request.optLong("interval_minutes", 60L))
            "certificate_renewal" -> request.optString("at", "").takeIf { it.isNotBlank() }?.let {
                scheduleCertificateTick(context, it)
            }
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

    private fun scheduleCertificateTick(context: Context, at: String) {
        val instant = runCatching { Instant.parse(at) }.getOrNull()
            ?: runCatching { OffsetDateTime.parse(at).toInstant() }.getOrNull() ?: return
        val delay = Duration.between(Instant.now(), instant).toMillis().coerceAtLeast(0L)
        try {
            val request = OneTimeWorkRequest.Builder(CertificateTickWorker::class.java)
                .setInitialDelay(delay, TimeUnit.MILLISECONDS).build()
            WorkManager.getInstance(context.applicationContext)
                .enqueueUniqueWork(UNIQUE_CERTIFICATE_TICK, ExistingWorkPolicy.REPLACE, request)
        } catch (_: Throwable) {
            // Ignore; Rust still schedules certificate renewal internally.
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
    MdmService.start(app)
    EngineHost.onEvent(app, kind)
    return ListenableWorker.Result.success()
}
