package app.mattrax.mdm

import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.os.Build
import android.os.IBinder

/**
 * Persistent Android shell around the Rust runtime. It keeps the process
 * eligible for the SSE wake stream and forwards OS events into the engine;
 * it contains no management logic.
 */
class MdmService : Service() {
    private var networkCallback: ConnectivityManager.NetworkCallback? = null
    private var packageReceiver: BroadcastReceiver? = null
    private var profileReceiver: BroadcastReceiver? = null

    override fun onCreate() {
        super.onCreate()
        AppContext.init(applicationContext)
        NotificationAdapter.ensureChannels(this)
        startForeground(
            NOTIFICATION_ID,
            NotificationAdapter.buildServiceNotification(this),
            ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
        )
        EngineHost.ensureStarted(applicationContext)
        ScheduleAdapter.ensureDefaultPeriodicSync(applicationContext)
        registerOsReceivers()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        EngineHost.ensureStarted(applicationContext)
        when (intent?.action) {
            ACTION_EVENT -> intent.getStringExtra(EXTRA_EVENT_KIND)?.takeIf { it.isNotBlank() }?.let {
                EngineHost.onEvent(applicationContext, it, intent.getStringExtra(EXTRA_PACKAGE))
            }
            ACTION_INTENT -> intent.getStringExtra(EXTRA_INTENT_JSON)?.takeIf { it.isNotBlank() }?.let {
                EngineHost.submitIntent(applicationContext, it)
            }
        }
        return START_STICKY
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onDestroy() {
        safely {
            networkCallback?.let {
                getSystemService(ConnectivityManager::class.java)?.unregisterNetworkCallback(it)
            }
        }
        safely { packageReceiver?.let { unregisterReceiver(it) } }
        safely { profileReceiver?.let { unregisterReceiver(it) } }
        super.onDestroy()
    }

    private fun registerOsReceivers() {
        val connectivity = getSystemService(ConnectivityManager::class.java)
        if (connectivity != null) {
            val callback = object : ConnectivityManager.NetworkCallback() {
                override fun onAvailable(network: Network) = notifyNetworkChanged()
                override fun onLost(network: Network) = notifyNetworkChanged()
                override fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) =
                    notifyNetworkChanged()

                private fun notifyNetworkChanged() {
                    EngineHost.onEvent(applicationContext, "network_changed")
                }
            }
            safely {
                connectivity.registerDefaultNetworkCallback(callback)
                networkCallback = callback
            }
        }
        packageReceiver = registerReceiver(
            filter(
                Intent.ACTION_PACKAGE_ADDED, Intent.ACTION_PACKAGE_REMOVED,
                Intent.ACTION_PACKAGE_REPLACED, Intent.ACTION_PACKAGE_CHANGED,
            ) { addDataScheme("package") },
        ) { EngineHost.onEvent(applicationContext, "package_changed", it.data?.schemeSpecificPart) }
        profileReceiver = registerReceiver(
            filter(
                Intent.ACTION_MANAGED_PROFILE_ADDED, Intent.ACTION_MANAGED_PROFILE_REMOVED,
                Intent.ACTION_MANAGED_PROFILE_AVAILABLE, Intent.ACTION_MANAGED_PROFILE_UNAVAILABLE,
                Intent.ACTION_PROFILE_ADDED, Intent.ACTION_PROFILE_REMOVED,
                "android.intent.action.USER_ADDED", "android.intent.action.USER_REMOVED",
            ),
        ) { EngineHost.onEvent(applicationContext, "profile_changed") }
    }

    private fun filter(vararg actions: String, configure: IntentFilter.() -> Unit = {}): IntentFilter =
        IntentFilter().apply {
            for (action in actions) addAction(action)
            configure()
        }

    private fun registerReceiver(
        intentFilter: IntentFilter,
        onReceive: (Intent) -> Unit,
    ): BroadcastReceiver? {
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) = onReceive(intent)
        }
        return try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                registerReceiver(receiver, intentFilter, Context.RECEIVER_NOT_EXPORTED)
            } else {
                @Suppress("DEPRECATION")
                registerReceiver(receiver, intentFilter)
            }
            receiver
        } catch (_: Throwable) {
            null
        }
    }

    private inline fun safely(block: () -> Unit) {
        try { block() } catch (_: Throwable) {}
    }

    companion object {
        private const val NOTIFICATION_ID = 0x4d44
        private const val ACTION_START = "app.mattrax.mdm.action.START"
        private const val ACTION_EVENT = "app.mattrax.mdm.action.EVENT"
        private const val ACTION_INTENT = "app.mattrax.mdm.action.INTENT"
        private const val EXTRA_EVENT_KIND = "event_kind"
        private const val EXTRA_PACKAGE = "package"
        private const val EXTRA_INTENT_JSON = "intent_json"

        private fun send(context: Context, action: String, configure: Intent.() -> Unit = {}): Boolean =
            try {
                context.startForegroundService(
                    Intent(context, MdmService::class.java).setAction(action).apply(configure),
                )
                true
            } catch (_: Throwable) {
                false
            }

        fun start(context: Context) {
            if (!send(context, ACTION_START)) EngineHost.ensureStarted(context)
        }

        fun dispatchEvent(context: Context, kind: String, packageName: String? = null) {
            val sent = send(context, ACTION_EVENT) {
                putExtra(EXTRA_EVENT_KIND, kind)
                if (packageName != null) putExtra(EXTRA_PACKAGE, packageName)
            }
            if (!sent) EngineHost.onEvent(context, kind, packageName)
        }

        fun submitIntent(context: Context, intentJson: String) {
            val sent = send(context, ACTION_INTENT) { putExtra(EXTRA_INTENT_JSON, intentJson) }
            if (!sent) EngineHost.submitIntent(context, intentJson)
        }
    }
}
