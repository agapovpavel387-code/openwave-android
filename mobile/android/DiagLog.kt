package dev.dioxus.main

import android.content.Context
import android.util.Log
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone

/**
 * Lightweight Android-side diagnostic log (`filesDir/OpenWave/logs/android.log`, rotated up to
 * three 1 MiB backups `.1`..`.3`). Bug reports combine this with Rust's `openwave.log` tails
 * (each with its own 128 KiB quota); nothing leaves the device unless the user exports a report.
 * Lines are buffered in memory and flushed at most once a second / every 16 KiB, and immediately
 * for warnings/errors, so verbose logging never does a synchronous file write per event.
 * Never log tokens, clipboard contents or QR link payloads.
 */
object DiagLog {
    private const val MAX_BYTES = 1024 * 1024L
    private const val MAX_BACKUPS = 3
    private const val FLUSH_BYTES = 16 * 1024
    private const val FLUSH_INTERVAL_MS = 1000L
    private var dir: File? = null
    private val pending = StringBuilder()
    private var lastFlush = 0L
    private val stampFormat = SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ss.SSS'Z'", Locale.US).apply {
        timeZone = TimeZone.getTimeZone("UTC")
    }

    @Synchronized
    fun init(context: Context) {
        if (dir != null) return
        val logs = File(context.applicationContext.filesDir, "OpenWave/logs")
        logs.mkdirs()
        dir = logs
    }

    @Synchronized
    fun flush() {
        flushLocked()
    }

    private fun flushLocked() {
        if (pending.isEmpty()) return
        lastFlush = System.currentTimeMillis()
        val d = dir ?: run {
            pending.setLength(0)
            return
        }
        val text = pending.toString()
        pending.setLength(0)
        try {
            val file = File(d, "android.log")
            if (file.length() + text.length > MAX_BYTES) {
                rotate(d)
            }
            file.appendText(text, Charsets.UTF_8)
        } catch (_: Throwable) {
        }
    }

    private fun rotate(dir: File) {
        try {
            val oldest = File(dir, "android.log.$MAX_BACKUPS")
            if (oldest.exists()) oldest.delete()
            for (i in MAX_BACKUPS - 1 downTo 1) {
                val from = File(dir, "android.log.$i")
                if (from.exists()) from.renameTo(File(dir, "android.log.${i + 1}"))
            }
            val current = File(dir, "android.log")
            if (current.exists()) current.renameTo(File(dir, "android.log.1"))
        } catch (_: Throwable) {
        }
    }

    @Synchronized
    private fun write(level: String, tag: String, message: String) {
        val clean = message.replace('\n', ' ').take(2000)
        val line = "${stampFormat.format(Date())} [$level] $tag: $clean\n"
        if (dir != null) {
            pending.append(line)
            val now = System.currentTimeMillis()
            if (level != "INFO" || pending.length >= FLUSH_BYTES ||
                now - lastFlush >= FLUSH_INTERVAL_MS
            ) {
                flushLocked()
            }
        }
        try {
            when (level) {
                "ERROR" -> Log.e("OpenWave", "$tag: $clean")
                "WARN" -> Log.w("OpenWave", "$tag: $clean")
                else -> Log.i("OpenWave", "$tag: $clean")
            }
        } catch (_: Throwable) {
        }
    }

    fun i(tag: String, message: String) = write("INFO", tag, message)
    fun w(tag: String, message: String) = write("WARN", tag, message)
    fun e(tag: String, message: String) = write("ERROR", tag, message)
    fun e(tag: String, message: String, err: Throwable) =
        write("ERROR", tag, "$message (${err.javaClass.simpleName}: ${err.message})")
}
