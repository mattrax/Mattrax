package app.mattrax.mdm

import android.app.Application
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

data class PendingLink(
    val rawUri: String,
    val summary: EnrollUriSummary,
)

class MdmViewModel(application: Application) : AndroidViewModel(application) {
    var snapshot by mutableStateOf(SnapshotParser.parse(EngineHost.snapshot(application)))
        private set

    var pendingLink by mutableStateOf<PendingLink?>(null)
        private set

    var busy by mutableStateOf(false)
        private set

    private var screenOpenedSubmitted = false
    private val submitMutex = Mutex()

    fun refresh() {
        if (busy) return
        val next = try {
            SnapshotParser.parse(EngineHost.snapshot(getApplication()))
        } catch (_: Throwable) {
            return
        }
        snapshot = next
    }

    private fun submit(intentJson: String) {
        if (busy) return
        busy = true
        viewModelScope.launch {
            try {
                val result = submitMutex.withLock {
                    withContext(Dispatchers.IO) {
                        EngineHost.submitIntent(getApplication(), intentJson)
                    }
                }
                snapshot = SnapshotParser.parse(result)
            } catch (_: Throwable) {
                snapshot = SnapshotParser.parse(EngineHost.emptySnapshot("engine_unavailable"))
            } finally {
                busy = false
            }
        }
    }

    fun onScreenOpened() {
        if (screenOpenedSubmitted) return
        screenOpenedSubmitted = true
        submit(EnrollmentIntents.screenOpened())
    }

    fun submitEnrollEmail(email: String, mode: String) {
        submit(EnrollmentIntents.enrollEmail(email.trim(), mode))
    }

    fun submitSyncNow() {
        submit(EnrollmentIntents.syncNow())
    }

    fun submitUnenroll() {
        submit(EnrollmentIntents.unenroll())
    }

    fun submitEnrollUri(rawUri: String) {
        submit(EnrollmentIntents.enrollUri(rawUri))
    }

    fun submitEnrollCallback(rawUri: String) {
        submit(EnrollmentIntents.enrollCallback(rawUri))
    }

    fun submitProvisioning(extras: Map<String, String>) {
        if (extras.isEmpty()) return
        submit(EnrollmentIntents.enrollProvisioning(extras))
    }

    fun proposeLink(rawUri: String, summary: EnrollUriSummary) {
        pendingLink = PendingLink(rawUri, summary)
    }

    fun confirmPendingLink() {
        val link = pendingLink ?: return
        pendingLink = null
        submitEnrollUri(link.rawUri)
    }

    fun dismissPendingLink() {
        pendingLink = null
    }
}
