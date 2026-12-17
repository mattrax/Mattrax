package app.mattrax.mdm

import android.content.Context
import androidx.work.ListenableWorker
import androidx.work.Worker
import androidx.work.WorkerParameters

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