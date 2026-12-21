package org.mewser.android

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import androidx.core.app.NotificationCompat
import java.io.File
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

class MewserService : Service() {

    private val executor: ExecutorService = Executors.newSingleThreadExecutor()

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        createNotificationChannel()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            stopSelf()
            return START_NOT_STICKY
        }

        val notification = buildNotification("Starting local daemon...")
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(
                NOTIFICATION_ID,
                notification,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC
            )
        } else {
            startForeground(NOTIFICATION_ID, notification)
        }

        executor.execute {
            try {
                val configPath = File(filesDir, "config.json").absolutePath
                val bundledMasterDns = File(applicationInfo.nativeLibraryDir, "libmasterdns.so")
                val masterDnsPath = if (bundledMasterDns.exists()) bundledMasterDns.absolutePath else null

                val url = NativeBridge.startDaemon(DEFAULT_BIND_ADDR, configPath, masterDnsPath)
                isRunning = true
                lastAuthUrl = url
                lastError = null
                updateNotification("Mewser Active")
                broadcastState(running = true, authUrl = url, error = null)
            } catch (err: Throwable) {
                isRunning = false
                lastAuthUrl = null
                lastError = err.message ?: "Failed to start daemon"
                broadcastState(running = false, authUrl = null, error = lastError)
                stopSelf()
            }
        }

        return START_NOT_STICKY
    }

    override fun onDestroy() {
        executor.execute {
            try {
                NativeBridge.stopDaemon()
            } catch (_: Throwable) {
            } finally {
                isRunning = false
                lastAuthUrl = null
                broadcastState(running = false, authUrl = null, error = lastError)
            }
        }
        executor.shutdown()
        super.onDestroy()
    }

    private fun createNotificationChannel() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val channel = NotificationChannel(
                CHANNEL_ID,
                "Mewser Daemon",
                NotificationManager.IMPORTANCE_LOW
            )
            val manager = getSystemService(NotificationManager::class.java)
            manager?.createNotificationChannel(channel)
        }
    }

    private fun updateNotification(text: String) {
        val manager = getSystemService(NotificationManager::class.java)
        manager?.notify(NOTIFICATION_ID, buildNotification(text))
    }

    private fun buildNotification(text: String): Notification {
        val openIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            putExtra(MainActivity.EXTRA_OPEN_NOW, true)
        }
        val openPending = PendingIntent.getActivity(
            this,
            0,
            openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )

        val stopIntent = Intent(this, MewserService::class.java).apply {
            action = ACTION_STOP
        }
        val stopPending = PendingIntent.getService(
            this,
            1,
            stopIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )

        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setContentTitle("Mewser Active")
            .setContentText(text)
            .setSmallIcon(android.R.drawable.ic_menu_compass)
            .setOngoing(true)
            .setContentIntent(openPending)
            .addAction(0, "Open", openPending)
            .addAction(0, "Stop", stopPending)
            .build()
    }

    private fun broadcastState(running: Boolean, authUrl: String?, error: String?) {
        val intent = Intent(ACTION_STATE_CHANGED).apply {
            setPackage(packageName)
            putExtra(EXTRA_RUNNING, running)
            putExtra(EXTRA_AUTH_URL, authUrl)
            putExtra(EXTRA_ERROR, error)
        }
        sendBroadcast(intent)
    }

    companion object {
        const val CHANNEL_ID = "mewser_daemon"
        const val NOTIFICATION_ID = 1001
        const val DEFAULT_BIND_ADDR = "127.0.0.1:4041"
        const val ACTION_STOP = "org.mewser.android.ACTION_STOP"
        const val ACTION_STATE_CHANGED = "org.mewser.android.STATE_CHANGED"
        const val EXTRA_RUNNING = "running"
        const val EXTRA_AUTH_URL = "auth_url"
        const val EXTRA_ERROR = "error"

        @Volatile
        var isRunning: Boolean = false
            private set

        @Volatile
        var lastAuthUrl: String? = null
            private set

        @Volatile
        var lastError: String? = null
            private set
    }
}
