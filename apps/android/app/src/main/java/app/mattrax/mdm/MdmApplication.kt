package app.mattrax.mdm

import android.app.Application

class MdmApplication : Application() {
    override fun onCreate() {
        super.onCreate()
        AppContext.init(this)
        NotificationAdapter.ensureChannels(this)
    }
}
