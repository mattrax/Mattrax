package app.mattrax.mdm

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import org.json.JSONObject

object NotificationAdapter {
    const val CHANNEL_SERVICE = "mattrax_service"
    const val CHANNEL_NOTIFY = "mattrax_notifications"

    fun ensureChannels(context: Context) {
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        val service = NotificationChannel(
            CHANNEL_SERVICE,
            "Mattrax background management",
            NotificationManager.IMPORTANCE_LOW,
        ).apply {
            description = "Keeps Mattrax connected while this device is managed."
            setShowBadge(false)
        }
        val general = NotificationChannel(
            CHANNEL_NOTIFY,
            "Mattrax notifications",
            NotificationManager.IMPORTANCE_DEFAULT,
        ).apply {
            description = "Notifications from your device administrator."
        }
        manager.createNotificationChannel(service)
        manager.createNotificationChannel(general)
    }

    fun buildServiceNotification(context: Context): Notification {
        ensureChannels(context)
        return Notification.Builder(context, CHANNEL_SERVICE)
            .setSmallIcon(R.drawable.ic_stat_mattrax)
            .setContentTitle("Mattrax")
            .setContentText("Managing this device")
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setShowWhen(false)
            .setCategory(Notification.CATEGORY_SERVICE)
            .setContentIntent(openAppIntent(context))
            .build()
    }

    fun notifyFromJson(context: Context, json: String) {
        val obj = try {
            JSONObject(json)
        } catch (_: Exception) {
            return
        }
        ensureChannels(context)
        val id = obj.optString("id", "mattrax").ifBlank { "mattrax" }
        val title = obj.optString("title", "Mattrax")
        val text = obj.optString("text", "")
        val ongoing = obj.optBoolean("ongoing", false)
        val builder = Notification.Builder(context, CHANNEL_NOTIFY)
            .setSmallIcon(R.drawable.ic_stat_mattrax)
            .setContentTitle(title)
            .setContentText(text)
            .setOngoing(ongoing)
            .setAutoCancel(!ongoing)
            .setContentIntent(openAppIntent(context))
        if (text.length > 80) {
            builder.setStyle(Notification.BigTextStyle().bigText(text))
        }
        val notification = builder.build()
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        manager.notify(id.hashCode(), notification)
    }

    private fun openAppIntent(context: Context): PendingIntent {
        val intent = Intent(context, MainActivity::class.java).apply {
            addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
        }
        return PendingIntent.getActivity(
            context,
            0,
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
    }
}
