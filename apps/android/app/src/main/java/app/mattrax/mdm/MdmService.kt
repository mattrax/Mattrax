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
            ACTION_EVENT -> {
                val kind = intent.getStringExtra(EXTRA_EVENT_KIND)
                if (!kind.isNullOrBlank()) {
                    EngineHost.onEvent(applicationContext, kind, intent.getStringExtra(EXTRA_PACKAGE))
                }
            }
            ACTION_INTENT -> {
                val json = intent.getStringExtra(EXTRA_INTENT_JSON)
                if (!json.isNullOrBlank()) {
                    EngineHost.submitIntent(applicationContext, json)
                }
            }
            else -> Unit
        }
        return START_STICKY
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onDestroy() {
        try {
            networkCallback?.let { callback ->
                getSystemService(ConnectivityManager::class.java)?.unregisterNetworkCallback(callback)
            }
        } catch (_: Throwable) {
        }
        try {
            packageReceiver?.let { unregisterReceiver(it) }
        } catch (_: Throwable) {
        }
        try {
            profileReceiver?.let { unregisterReceiver(it) }
        } catch (_: Throwable) {
        }
        super.onDestroy()
    }

    private fun registerOsReceivers() {
        val connectivity = getSystemService(ConnectivityManager::class.java)
        if (connectivity != null) {
            val callback = object : ConnectivityManager.NetworkCallback() {
                override fun onAvailable(network: Network) {
                    EngineHost.onEvent(applicationContext, "network_changed")
                }

                override fun onLost(network: Network) {
                    EngineHost.onEvent(applicationContext, "network_changed")
                }

                override fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) {
                    EngineHost.onEvent(applicationContext, "network_changed")
                }
            }
            try {
                connectivity.registerDefaultNetworkCallback(callback)
                networkCallback = callback
            } catch (_: Throwable) {
            }
        }

        val packageFilter = IntentFilter().apply {
            addAction(Intent.ACTION_PACKAGE_ADDED)
            addAction(Intent.ACTION_PACKAGE_REMOVED)
            addAction(Intent.ACTION_PACKAGE_REPLACED)
            addAction(Intent.ACTION_PACKAGE_CHANGED)
            addDataScheme("package")
        }
        val packageListener = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) {
                val packageName = intent.data?.schemeSpecificPart
                EngineHost.onEvent(applicationContext, "package_changed", packageName)
            }
        }
        if (registerSafely(packageListener, packageFilter)) {
            packageReceiver = packageListener
        }

        val profileFilter = IntentFilter().apply {
            addAction(Intent.ACTION_MANAGED_PROFILE_ADDED)
            addAction(Intent.ACTION_MANAGED_PROFILE_REMOVED)
            addAction(Intent.ACTION_MANAGED_PROFILE_AVAILABLE)
            addAction(Intent.ACTION_MANAGED_PROFILE_UNAVAILABLE)
            addAction(Intent.ACTION_PROFILE_ADDED)
            addAction(Intent.ACTION_PROFILE_REMOVED)
            addAction("android.intent.action.USER_ADDED")
            addAction("android.intent.action.USER_REMOVED")
        }
        val profileListener = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) {
                EngineHost.onEvent(applicationContext, "profile_changed")
            }
        }
        if (registerSafely(profileListener, profileFilter)) {
            profileReceiver = profileListener
        }
    }

    private fun registerSafely(receiver: BroadcastReceiver, filter: IntentFilter): Boolean =
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED)
            } else {
                @Suppress("DEPRECATION")
                registerReceiver(receiver, filter)
            }
            true
        } catch (_: Throwable) {
            false
        }

    companion object {
        private const val NOTIFICATION_ID = 0x4d44
        private const val ACTION_START = "app.mattrax.mdm.action.START"
        private const val ACTION_EVENT = "app.mattrax.mdm.action.EVENT"
        private const val ACTION_INTENT = "app.mattrax.mdm.action.INTENT"
        private const val EXTRA_EVENT_KIND = "event_kind"
        private const val EXTRA_PACKAGE = "package"
        private const val EXTRA_INTENT_JSON = "intent_json"

        fun start(context: Context) {
            try {
                context.startForegroundService(
                    Intent(context, MdmService::class.java).setAction(ACTION_START),
                )
            } catch (_: Throwable) {
                EngineHost.ensureStarted(context)
            }
        }

        fun dispatchEvent(context: Context, kind: String, packageName: String? = null) {
            val intent = Intent(context, MdmService::class.java)
                .setAction(ACTION_EVENT)
                .putExtra(EXTRA_EVENT_KIND, kind)
            if (packageName != null) intent.putExtra(EXTRA_PACKAGE, packageName)
            try {
                context.startForegroundService(intent)
            } catch (_: Throwable) {
                EngineHost.onEvent(context, kind, packageName)
            }
        }

        fun submitIntent(context: Context, intentJson: String) {
            val intent = Intent(context, MdmService::class.java)
                .setAction(ACTION_INTENT)
                .putExtra(EXTRA_INTENT_JSON, intentJson)
            try {
                context.startForegroundService(intent)
            } catch (_: Throwable) {
                EngineHost.submitIntent(context, intentJson)
            }
        }
    }
}
