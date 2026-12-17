package app.mattrax.mdm

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.lifecycle.ViewModelProvider

class MainActivity : ComponentActivity() {
    private lateinit var model: MdmViewModel

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge(
            statusBarStyle = SystemBarStyle.auto(
                android.graphics.Color.TRANSPARENT,
                android.graphics.Color.TRANSPARENT,
            ),
        )
        AppContext.init(applicationContext)
        NotificationAdapter.ensureChannels(this)
        model = ViewModelProvider(this)[MdmViewModel::class.java]
        MdmService.start(this)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), NOTIFICATION_PERMISSION_REQUEST)
        processIntent(intent)
        setContent { MattraxTheme { MdmApp(model) } }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        processIntent(intent)
    }

    override fun onResume() {
        super.onResume()
        if (::model.isInitialized) model.refresh()
    }

    private fun processIntent(intent: Intent?) {
        if (intent == null) return
        val extras = ProvisioningIntentExtractor.extract(intent)
        if (extras.isNotEmpty()) model.submitProvisioning(extras)
        val data: Uri = intent.data ?: return
        if (!data.scheme.equals("mattrax", ignoreCase = true)) return
        val raw = data.toString()
        val summary = EnrollUriInspector.inspect(raw)
        when (summary.kind) {
            EnrollUriSummary.Kind.CALLBACK -> model.submitEnrollCallback(raw)
            EnrollUriSummary.Kind.TOKEN, EnrollUriSummary.Kind.EMAIL -> model.proposeLink(raw, summary)
            EnrollUriSummary.Kind.BARE, EnrollUriSummary.Kind.INVALID -> model.submitEnrollUri(raw)
        }
    }

    companion object {
        private const val NOTIFICATION_PERMISSION_REQUEST = 1001
    }
}
