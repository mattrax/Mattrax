package app.mattrax.mdm

import android.content.Context
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.ExistingWorkPolicy
import androidx.work.OneTimeWorkRequest
import androidx.work.PeriodicWorkRequest
import androidx.work.WorkManager
import org.json.JSONObject
import java.time.Duration
import java.time.Instant
import java.util.concurrent.TimeUnit

object ScheduleAdapter {
    private const val UNIQUE_PERIODIC_SYNC = "mattrax-periodic-sync"
    private const val UNIQUE_CERTIFICATE_TICK = "mattrax-certificate-tick"

    fun schedule(context: Context, workJson: String) {
        val request = try {
            JSONObject(workJson)
        } catch (_: Exception) {
            return
        }
        when (request.optString("kind", "")) {
            "periodic_sync" -> {
                val minutes = request.optLong("interval_minutes", 60L)
                schedulePeriodicSync(context, minutes)
            }
            "certificate_renewal" -> {
                val at = request.optString("at", "")
                if (at.isNotBlank()) scheduleCertificateTick(context, at)
            }
        }
    }

    fun schedulePeriodicSync(context: Context, intervalMinutes: Long) {
        val minutes = intervalMinutes.coerceAtLeast(15L)
        try {
            val request = PeriodicWorkRequest.Builder(
                PeriodicSyncWorker::class.java,
                minutes,
                TimeUnit.MINUTES,
            ).build()
            WorkManager.getInstance(context.applicationContext)
                .enqueueUniquePeriodicWork(UNIQUE_PERIODIC_SYNC, ExistingPeriodicWorkPolicy.UPDATE, request)
        } catch (_: Throwable) {
            // WorkManager may not be available in a unit-test or stripped process.
        }
    }

    fun ensureDefaultPeriodicSync(context: Context) {
        try {
            val request = PeriodicWorkRequest.Builder(
                PeriodicSyncWorker::class.java,
                60L,
                TimeUnit.MINUTES,
            ).build()
            WorkManager.getInstance(context.applicationContext)
                .enqueueUniquePeriodicWork(UNIQUE_PERIODIC_SYNC, ExistingPeriodicWorkPolicy.KEEP, request)
        } catch (_: Throwable) {
            // Ignore; the foreground service still schedules from Rust.
        }
    }

    private fun scheduleCertificateTick(context: Context, at: String) {
        val instant = try {
            Instant.parse(at)
        } catch (_: Exception) {
            try {
                java.time.OffsetDateTime.parse(at).toInstant()
            } catch (_: Exception) {
                return
            }
        }
        val delay = Duration.between(Instant.now(), instant).toMillis().coerceAtLeast(0L)
        try {
            val request = OneTimeWorkRequest.Builder(CertificateTickWorker::class.java)
                .setInitialDelay(delay, TimeUnit.MILLISECONDS)
                .build()
            WorkManager.getInstance(context.applicationContext)
                .enqueueUniqueWork(UNIQUE_CERTIFICATE_TICK, ExistingWorkPolicy.REPLACE, request)
        } catch (_: Throwable) {
            // Ignore; Rust still schedules certificate renewal internally.
        }
    }
}
