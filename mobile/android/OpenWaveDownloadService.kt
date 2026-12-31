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
    val pauseLabel: String = "Pause",
    val cancelLabel: String = "Cancel",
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
    private var lastNotificationKey: String = ""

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
        val action = intent?.action
        if (action == ACTION_PAUSE || action == ACTION_CANCEL) {
            DiagLog.i("download", "notification_action ${action ?: ""} state=${latest.state}")
            // Notification actions come from an active FGS; promote first so a foreground-service
            // PendingIntent on Android 12+ always satisfies the startForeground contract.
            promoteToForeground()
            try {
                OpenWaveBridge.nativeOnDownloadAction(
                    if (action == ACTION_PAUSE) "pause" else "cancel"
                )
            } catch (_: Throwable) {
            }
            return START_NOT_STICKY
        }
        DiagLog.i("download", "service_onStartCommand state=${latest.state}")
        if (!isLive(latest.state)) {
            stopForegroundAndSelf("start_not_live")
            return START_NOT_STICKY
        }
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
        if (!isLive(next.state)) {
            // waiting / paused / stop: no transfer is happening, so release every lock and tear
            // down the foreground service. Rust keeps the queue and re-starts it when work resumes.
            stopForegroundAndSelf("state_${next.state}")
            return
        }
        if (!inForeground) return
        createChannel(next.channel)
        // Locks only while bytes are actually moving; queued jobs hold the FGS briefly but no lock.
        setLocks(next.state == "running")
        val pct = if (next.state == "running" && next.total > 0L) {
            (next.done.coerceIn(0L, next.total) * 100L / next.total).toInt()
        } else -1
        val key = "${next.state}|${next.title}|${next.text}|$pct|${next.count}"
        if (key == lastNotificationKey) return
        lastNotificationKey = key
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
        if (isLive(s.state)) {
            val pause = actionPendingIntent(ACTION_PAUSE, 2)
            val cancel = actionPendingIntent(ACTION_CANCEL, 3)
            builder.addAction(
                Notification.Action.Builder(
                    android.graphics.drawable.Icon.createWithResource(
                        this,
                        android.R.drawable.ic_media_pause,
                    ),
                    s.pauseLabel,
                    pause,
                ).build()
            )
            builder.addAction(
                Notification.Action.Builder(
                    android.graphics.drawable.Icon.createWithResource(
                        this,
                        android.R.drawable.ic_menu_close_clear_cancel,
                    ),
                    s.cancelLabel,
                    cancel,
                ).build()
            )
        }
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

    private fun actionPendingIntent(action: String, requestCode: Int): PendingIntent {
        val intent = Intent(this, OpenWaveDownloadService::class.java).setAction(action)
        return if (Build.VERSION.SDK_INT >= 26) {
            PendingIntent.getForegroundService(
                this,
                requestCode,
                intent,
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
        } else {
            PendingIntent.getService(
                this,
                requestCode,
                intent,
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
        }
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
            releaseLocks("not_running")
            return
        }
        try {
            if (wifiLock == null) {
                val wm = applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager
                // Plain WIFI_MODE_FULL: keeps the Wi-Fi radio awake for an active transfer without
                // the high-performance/low-latency power cost of the low-latency mode.
                wifiLock = wm.createWifiLock(
                    WifiManager.WIFI_MODE_FULL,
                    "openwave:download",
                ).apply {
                    setReferenceCounted(false)
                    acquire()
                }
                DiagLog.i("download", "wifi_lock_acquire")
            }
        } catch (e: Throwable) {
            Log.w("OpenWave", "cannot acquire download WifiLock", e)
            DiagLog.w("download", "wifi_lock_failed ${e.javaClass.simpleName}: ${e.message}")
        }
        try {
            val lock = wakeLock
            if (lock == null) {
                val pm = getSystemService(Context.POWER_SERVICE) as PowerManager
                val created = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "openwave:download").apply {
                    setReferenceCounted(false)
                }
                created.acquire(WAKE_TIMEOUT_MS)
                wakeLock = created
                DiagLog.i("download", "wake_lock_acquire timeout_ms=$WAKE_TIMEOUT_MS")
            } else {
                // Progress snapshots arrive at most once a second while running; each one renews
                // the timeout so a stalled transfer cannot hold the CPU awake indefinitely.
                if (lock.isHeld) lock.acquire(WAKE_TIMEOUT_MS)
            }
        } catch (e: Throwable) {
            Log.w("OpenWave", "cannot acquire download WakeLock", e)
            DiagLog.w("download", "wake_lock_failed ${e.javaClass.simpleName}: ${e.message}")
        }
    }

    private fun releaseLocks(reason: String) {
        val hadWifi = wifiLock != null
        val hadWake = wakeLock != null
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
        if (hadWifi || hadWake) {
            DiagLog.i("download", "locks_release reason=$reason wifi=$hadWifi wake=$hadWake")
        }
    }

    private fun stopForegroundAndSelf(reason: String) {
        DiagLog.i("download", "service_stop reason=$reason state=${snapshot.state}")
        releaseLocks(reason)
        if (inForeground) {
            try {
                stopForeground(STOP_FOREGROUND_REMOVE)
            } catch (_: Throwable) {
            }
            DiagLog.i("download", "foreground_stopped reason=$reason")
        }
        inForeground = false
        lastNotificationKey = ""
        if (active === this) active = null
        stopSelf()
    }

    private fun stopNow() {
        DiagLog.i("download", "service_stopNow")
        stopForegroundAndSelf("stopNow")
    }

    override fun onDestroy() {
        DiagLog.i("download", "service_onDestroy")
        if (active === this) active = null
        releaseLocks("destroy")
        inForeground = false
        super.onDestroy()
    }

    fun stateSnapshot(): JSONObject {
        val out = JSONObject()
        out.put("state", snapshot.state)
        out.put("count", snapshot.count)
        out.put("done", snapshot.done)
        out.put("total", snapshot.total)
        out.put("in_foreground", inForeground)
        out.put("wake_lock", wakeLock?.isHeld == true)
        out.put("wifi_lock", wifiLock?.isHeld == true)
        return out
    }

    companion object {
        private const val CHANNEL_ID = "openwave_downloads"
        private const val NOTIF_ID = 4101
        private const val WAKE_TIMEOUT_MS = 10 * 60 * 1000L
        private const val ACTION_PAUSE = "dev.dioxus.main.action.DOWNLOAD_PAUSE"
        private const val ACTION_CANCEL = "dev.dioxus.main.action.DOWNLOAD_CANCEL"

        @Volatile
        var active: OpenWaveDownloadService? = null

        @Volatile
        private var latest: DownloadSnapshot = DownloadSnapshot()

        private fun isLive(state: String): Boolean = state == "running" || state == "queued"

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
                    pauseLabel = snapshotText(o, "pause_label", "Pause"),
                    cancelLabel = snapshotText(o, "cancel_label", "Cancel"),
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
            if (!isLive(next.state)) {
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
