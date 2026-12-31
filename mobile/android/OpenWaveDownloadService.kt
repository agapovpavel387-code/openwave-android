package dev.dioxus.main

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import android.util.Log
import org.json.JSONObject

/** Snapshot pushed by Rust (`features::pc_downloads::service_payload`). */
data class DownloadSnapshot(
    val state: String = "stop", // running | queued | waiting | paused | stop
    val title: String = "OpenWave",
    val text: String = "",
    val done: Long = 0L,
    val total: Long = 0L,
    val count: Int = 0,
    val channel: String = "OpenWave",
)

private fun snapshotText(obj: JSONObject, key: String, fallback: String): String {
    if (obj.isNull(key)) return fallback
    val value = obj.optString(key, "")
    return if (value.isEmpty()) fallback else value
}

/**
 * ConnectivityManager callback -> JNI event `nativeOnNetworkState(json)` for Rust's PC-download
 * watcher. Keeps working while the activity is gone (application context), and is safe to call
 * repeatedly.
 */
object OpenWaveNetworkMonitor {
    private var registered = false
    private var manager: ConnectivityManager? = null
    @Volatile
    private var lastJson: String = ""
    @Volatile
    private var currentNetwork: Network? = null

    // registerDefaultNetworkCallback + callback-scoped state: onLost() must not re-read
    // cm.activeNetwork, because it can still point at the disappearing network for a short
    // moment (airplane mode otherwise leaves Rust thinking Wi-Fi is online and keeps downloading).
    private val callback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            currentNetwork = network
            val caps = try { manager?.getNetworkCapabilities(network) } catch (_: Throwable) { null }
            emitCaps(caps)
        }

        override fun onLost(network: Network) {
            if (currentNetwork == null || currentNetwork == network) {
                currentNetwork = null
                emitOffline()
            }
        }

        override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) {
            if (currentNetwork == network) emitCaps(caps)
        }
    }

    @Synchronized
    fun ensureRegistered(context: Context) {
        if (registered) return
        val app = context.applicationContext
        val cm = app.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager ?: return
        manager = cm
        try {
            cm.registerDefaultNetworkCallback(callback)
            registered = true
            DiagLog.i("network", "callback_registered default")
        } catch (e: Exception) {
            Log.w("OpenWave", "network callback registration failed", e)
            DiagLog.e("network", "callback_registration_failed", e)
        }
        val net = try { cm.activeNetwork } catch (_: Throwable) { null }
        currentNetwork = net
        if (net == null) {
            emitOffline()
        } else {
            val caps = try { cm.getNetworkCapabilities(net) } catch (_: Throwable) { null }
            emitCaps(caps)
        }
    }

    private fun emitOffline() = publishState(false, false, false)

    private fun emitCaps(caps: NetworkCapabilities?) {
        try {
            val wifi = caps?.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) == true
            val ethernet = caps?.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET) == true
            val cellular = caps?.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) == true
            val online = caps != null && (wifi || ethernet || cellular)
            val unmetered =
                caps?.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED) == true
            publishState(online, wifi || ethernet, if (!online) false else !unmetered)
        } catch (e: Exception) {
            Log.w("OpenWave", "cannot read network state", e)
            DiagLog.e("network", "read_state_failed", e)
        }
    }

    private fun publishState(online: Boolean, wifi: Boolean, metered: Boolean) {
        try {
            val out = JSONObject()
            out.put("online", online)
            out.put("wifi", wifi)
            out.put("metered", metered)
            val json = out.toString()
            if (json != lastJson) {
                lastJson = json
                DiagLog.i("network", "state $json")
                try {
                    OpenWaveBridge.nativeOnNetworkState(json)
                } catch (_: Throwable) {
                }
            }
        } catch (e: Exception) {
            Log.w("OpenWave", "cannot publish network state", e)
            DiagLog.e("network", "publish_state_failed", e)
        }
    }
}

/**
 * Separate foreground service (`dataSync`) for PC-audio downloads. Distinct from
 * OpenWavePlaybackService (mediaPlayback); exported=false, commands come only from the
 * in-process Rust engine via `OpenWaveHost.platformCall("downloadService", payload)`.
 */
class OpenWaveDownloadService : Service() {
    private var inForeground = false
    private var wifiLock: WifiManager.WifiLock? = null
    private var wakeLock: PowerManager.WakeLock? = null
    private var snapshot: DownloadSnapshot = latest
    private var loggedState: String = ""

    override fun onCreate() {
        super.onCreate()
        DiagLog.init(applicationContext)
        DiagLog.i("download", "service_onCreate state=${snapshot.state} count=${snapshot.count}")
        active = this
        OpenWaveNetworkMonitor.ensureRegistered(this)
        createChannel(latest.channel)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        // No command data travels through Intent extras; Rust pushes snapshots in-process.
        if (!promoteToForeground()) return START_NOT_STICKY
        applySnapshot(latest)
        return START_NOT_STICKY
    }

    override fun onBind(intent: Intent?): IBinder? = null

    private fun promoteToForeground(): Boolean {
        if (inForeground) return true
        return try {
            val notification = buildNotification(snapshot)
            if (Build.VERSION.SDK_INT >= 29) {
                startForeground(
                    NOTIF_ID,
                    notification,
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
                )
            } else {
                startForeground(NOTIF_ID, notification)
            }
            inForeground = true
            DiagLog.i("download", "foreground_started state=${snapshot.state}")
            true
        } catch (e: Exception) {
            Log.e("OpenWave", "download service startForeground failed", e)
            DiagLog.e("download", "foreground_start_failed", e)
            notifyBlocked()
            stopSelf()
            false
        }
    }

    private fun applySnapshot(next: DownloadSnapshot) {
        snapshot = next
        if (next.state != loggedState) {
            loggedState = next.state
            DiagLog.i(
                "download",
                "state=${next.state} count=${next.count} done=${next.done} total=${next.total} text=${next.text}"
            )
        }
        if (next.state == "stop") {
            releaseLocks()
            if (inForeground) {
                try {
                    stopForeground(STOP_FOREGROUND_REMOVE)
                } catch (_: Throwable) {
                }
            }
            inForeground = false
            active = null
            stopSelf()
            return
        }
        if (!inForeground) return
        createChannel(next.channel)
        setLocks(next.state == "running" || next.state == "queued")
        try {
            val nm = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
            nm.notify(NOTIF_ID, buildNotification(next))
        } catch (e: Exception) {
            Log.w("OpenWave", "cannot update download notification", e)
        }
    }

    private fun buildNotification(s: DownloadSnapshot): Notification {
        val launch = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val pending = PendingIntent.getActivity(
            this,
            1,
            launch,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val builder = Notification.Builder(this, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.stat_sys_download)
            .setContentTitle(s.title.ifEmpty { "OpenWave" })
            .setContentText(s.text)
            .setContentIntent(pending)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setShowWhen(false)
            .setCategory(Notification.CATEGORY_PROGRESS)
            .setVisibility(Notification.VISIBILITY_PUBLIC)
        when {
            s.state == "running" && s.total > 0L -> {
                val pct = ((s.done.coerceIn(0L, s.total) * 100L) / s.total).toInt()
                builder.setProgress(100, pct, false)
            }
            s.state == "running" || s.state == "queued" -> builder.setProgress(0, 0, true)
            else -> builder.setProgress(0, 0, false)
        }
        return builder.build()
    }

    private fun createChannel(name: String) {
        try {
            val nm = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
            val channel = NotificationChannel(
                CHANNEL_ID,
                name.ifEmpty { "OpenWave" },
                NotificationManager.IMPORTANCE_LOW,
            )
            channel.setShowBadge(false)
            nm.createNotificationChannel(channel)
        } catch (e: Exception) {
            Log.w("OpenWave", "cannot create download channel", e)
        }
    }

    @Suppress("DEPRECATION")
    private fun setLocks(active: Boolean) {
        if (!active) {
            releaseLocks()
            return
        }
        try {
            if (wifiLock == null) {
                val wm = applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager
                val mode = if (Build.VERSION.SDK_INT >= 29) {
                    WifiManager.WIFI_MODE_FULL_LOW_LATENCY
                } else {
                    WifiManager.WIFI_MODE_FULL_HIGH_PERF
                }
                wifiLock = wm.createWifiLock(mode, "openwave:download").apply {
                    setReferenceCounted(false)
                    acquire()
                }
            }
        } catch (e: Throwable) {
            Log.w("OpenWave", "cannot acquire download WifiLock", e)
            DiagLog.w("download", "wifi_lock_failed ${e.javaClass.simpleName}: ${e.message}")
        }
        try {
            if (wakeLock == null) {
                val pm = getSystemService(Context.POWER_SERVICE) as PowerManager
                wakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "openwave:download").apply {
                    setReferenceCounted(false)
                    // No timeout: large batches can exceed 6h; releaseLocks() is symmetric on
                    // pause/wait/stop/destroy and the OS drops the lock if the process dies.
                    acquire()
                }
            }
        } catch (e: Throwable) {
            Log.w("OpenWave", "cannot acquire download WakeLock", e)
            DiagLog.w("download", "wake_lock_failed ${e.javaClass.simpleName}: ${e.message}")
        }
    }

    private fun releaseLocks() {
        try {
            wifiLock?.let { if (it.isHeld) it.release() }
        } catch (_: Throwable) {
        }
        wifiLock = null
        try {
            wakeLock?.let { if (it.isHeld) it.release() }
        } catch (_: Throwable) {
        }
        wakeLock = null
    }

    private fun stopNow() {
        DiagLog.i("download", "service_stopNow")
        releaseLocks()
        if (inForeground) {
            try {
                stopForeground(STOP_FOREGROUND_REMOVE)
            } catch (_: Throwable) {
            }
        }
        inForeground = false
        active = null
        stopSelf()
    }

    override fun onDestroy() {
        DiagLog.i("download", "service_onDestroy")
        if (active === this) active = null
        releaseLocks()
        inForeground = false
        super.onDestroy()
    }

    companion object {
        private const val CHANNEL_ID = "openwave_downloads"
        private const val NOTIF_ID = 4101

        @Volatile
        var active: OpenWaveDownloadService? = null

        @Volatile
        private var latest: DownloadSnapshot = DownloadSnapshot()

        private fun parseSnapshot(payload: String): DownloadSnapshot {
            return try {
                val o = JSONObject(payload)
                DownloadSnapshot(
                    state = snapshotText(o, "state", "stop"),
                    title = snapshotText(o, "title", "OpenWave"),
                    text = snapshotText(o, "text", ""),
                    done = o.optLong("done", 0L),
                    total = o.optLong("total", 0L),
                    count = o.optInt("count", 0),
                    channel = snapshotText(o, "channel", "OpenWave"),
                )
            } catch (e: Exception) {
                Log.w("OpenWave", "bad download service snapshot", e)
                DownloadSnapshot()
            }
        }

        private fun notifyBlocked() {
            try {
                OpenWaveBridge.nativeOnDownloadServiceBlocked()
            } catch (_: Throwable) {
            }
        }

        /** Called from `OpenWaveHost.platformCall("downloadService", payload)` on the UI thread. */
        @JvmStatic
        fun syncFromEngine(context: Context, payload: String) {
            val app = context.applicationContext
            val next = parseSnapshot(payload)
            latest = next
            val current = active
            if (current != null) {
                current.applySnapshot(next)
                return
            }
            if (next.state == "stop") {
                cancelNotification(app)
                return
            }
            val intent = Intent(app, OpenWaveDownloadService::class.java)
            try {
                if (Build.VERSION.SDK_INT >= 26) {
                    app.startForegroundService(intent)
                } else {
                    app.startService(intent)
                }
                DiagLog.i("download", "start_foreground_service state=${next.state} count=${next.count}")
            } catch (e: Exception) {
                // C7: Android 12+/15 background restriction. Queue stays Queued in Rust and the
                // watcher retries on the next MainActivity.onResume foreground event.
                Log.w("OpenWave", "download service start blocked in background", e)
                DiagLog.w("download", "start_blocked state=${next.state}: ${e.javaClass.simpleName}: ${e.message}")
                notifyBlocked()
            }
        }

        @JvmStatic
        fun stopNow(context: Context) {
            val current = active
            if (current != null) {
                current.stopNow()
            } else {
                cancelNotification(context.applicationContext)
            }
        }

        private fun cancelNotification(context: Context) {
            try {
                val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
                nm.cancel(NOTIF_ID)
            } catch (_: Throwable) {
            }
        }
    }
}
