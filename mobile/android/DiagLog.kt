package dev.dioxus.main

import android.content.Context
import android.util.Log
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone

/**
 * Lightweight Android-side diagnostic log (`filesDir/OpenWave/logs/android.log`, rotated once at
 * 1 MiB). Bug reports combine this with Rust's `openwave.log`; nothing leaves the device unless
 * the user exports a report. Never log tokens, clipboard contents or QR link payloads.
 */
object DiagLog {
    private const val MAX_BYTES = 1024 * 1024L
    private var dir: File? = null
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
    private fun write(level: String, tag: String, message: String) {
        val clean = message.replace('\n', ' ').take(2000)
        val line = "${stampFormat.format(Date())} [$level] $tag: $clean\n"
        try {
            val d = dir
            if (d != null) {
                val file = File(d, "android.log")
                if (file.length() > MAX_BYTES) {
                    val backup = File(d, "android.log.1")
                    if (backup.exists()) backup.delete()
                    file.renameTo(backup)
                }
                file.appendText(line, Charsets.UTF_8)
            }
        } catch (_: Throwable) {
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
