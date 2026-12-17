package app.mattrax.mdm

import android.content.Context
import androidx.work.Worker
import androidx.work.WorkerParameters

class PeriodicSyncWorker(
    context: Context,
    params: WorkerParameters,
) : Worker(context, params) {
    override fun doWork(): Result {
        val app = applicationContext
        MdmService.start(app)
        EngineHost.onEvent(app, "periodic_tick")
        return Result.success()
    }
}

class CertificateTickWorker(
    context: Context,
    params: WorkerParameters,
) : Worker(context, params) {
    override fun doWork(): Result {
        val app = applicationContext
        MdmService.start(app)
        EngineHost.onEvent(app, "certificate_tick")
        return Result.success()
    }
}
