package dev.dioxus.main

import android.Manifest
import android.app.Activity
import android.app.PendingIntent
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.media.AudioManager
import android.media.audiofx.BassBoost
import android.media.audiofx.Equalizer
import android.media.audiofx.LoudnessEnhancer
import android.media.audiofx.PresetReverb
import android.media.audiofx.Visualizer
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import android.util.Log
import androidx.activity.OnBackPressedCallback
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.ForwardingPlayer
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.PlaybackException
import androidx.media3.common.PlaybackParameters
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.session.MediaSession
import androidx.media3.session.MediaSessionService
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import kotlin.math.pow

typealias BuildConfig = app.openwave.player.BuildConfig

/** Read a string field without turning JSONObject.NULL into the literal text "null". */
private fun JSONObject.optText(key: String): String =
    if (isNull(key)) "" else optString(key, "")

/**
 * Entry point generated into the Android project by `dx` (see Dioxus.toml
 * `[application] android_main_activity`).
 *
 * Dioxus/Wry use their own `WryActivity`; we only add the app-private files
 * directory to the process environment before the webview and Rust start so
 * `platform::paths` can persist OpenWave data under `filesDir/OpenWave`.
 * (The Rust side also resolves filesDir through JNI as a fallback.)
 */
class MainActivity : WryActivity() {
    // Wry would drive WebView history itself; OpenWave routes Back through Rust so dialogs and
    // the in-app router are handled and the root screen minimizes instead of killing playback.
    override val handleBackNavigation: Boolean = false

    private var pendingRequestId = 0L
    private var pendingMode = ""
    private var pendingSaveSource: String? = null
    private var pendingFolderRequestId = 0L
    private var pendingFolderFiles: JSONArray? = null
    private var pendingScanRequestId = 0L
    private var pendingAudioRequestId = 0L
    private var keyboardShown = false

    private val filePicker =
        registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
            onFilePickerResult(result.resultCode, result.data)
        }

    private val qrScanner =
        registerForActivityResult(ScanContract()) { result ->
            val rid = pendingScanRequestId
            pendingScanRequestId = 0
            val contents = result.contents
            if (contents != null) {
                OpenWaveBridge.nativeOnPlatformResult(rid, JSONObject.quote(contents))
            } else {
                OpenWaveBridge.nativeOnPlatformResult(rid, "null")
            }
        }

    private val cameraPermission =
        registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
            val rid = pendingScanRequestId
            if (granted) {
                launchQrScanner(rid)
            } else {
                pendingScanRequestId = 0
                OpenWaveBridge.nativeOnPlatformResult(rid, "null")
            }
        }

    fun scanQr(requestId: Long) {
        pendingScanRequestId = requestId
        if (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
            launchQrScanner(requestId)
        } else {
            try {
                cameraPermission.launch(Manifest.permission.CAMERA)
            } catch (e: Exception) {
                Log.e("OpenWave", "cannot request camera permission", e)
                pendingScanRequestId = 0
                OpenWaveBridge.nativeOnPlatformResult(requestId, "null")
            }
        }
    }

    private fun launchQrScanner(requestId: Long) {
        val options = ScanOptions()
        options.setBeepEnabled(false)
        options.setOrientationLocked(false)
        try {
            qrScanner.launch(options)
        } catch (e: Exception) {
            Log.e("OpenWave", "cannot launch QR scanner", e)
            pendingScanRequestId = 0
            OpenWaveBridge.nativeOnPlatformResult(requestId, "null")
        }
    }

    private val audioPermission =
        registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
            val rid = pendingAudioRequestId
            pendingAudioRequestId = 0
            OpenWaveBridge.nativeOnPlatformResult(rid, if (granted) "true" else "false")
        }

    fun requestAudioPermission(requestId: Long) {
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) {
            OpenWaveBridge.nativeOnPlatformResult(requestId, "true")
            return
        }
        pendingAudioRequestId = requestId
        try {
            audioPermission.launch(Manifest.permission.RECORD_AUDIO)
        } catch (e: Exception) {
            Log.e("OpenWave", "cannot request audio permission", e)
            pendingAudioRequestId = 0
            OpenWaveBridge.nativeOnPlatformResult(requestId, "false")
        }
    }

    /** Color the system status/navigation bars to match the app theme (no white strips). */
    fun applySystemBars(dark: Boolean) {
        val bg = if (dark) Color.parseColor("#0f0f0e") else Color.parseColor("#e9e6df")
        if (Build.VERSION.SDK_INT >= 29) {
            window.isNavigationBarContrastEnforced = false
            window.isStatusBarContrastEnforced = false
        }
        window.statusBarColor = bg
        window.navigationBarColor = bg
        val controller = WindowCompat.getInsetsController(window, window.decorView)
        controller.isAppearanceLightStatusBars = !dark
        controller.isAppearanceLightNavigationBars = !dark
    }

    private val folderPicker =
        registerForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
            onFolderPickerResult(uri)
        }

    override fun onCreate(savedInstanceState: Bundle?) {
        current = this
        System.setProperty("ANDROID_APP_FILES_DIR", filesDir.absolutePath)
        // Give Rust a Java object + application context it can call back into without FindClass
        // (JNI FindClass on a native thread cannot see app classes).
        DiagLog.init(applicationContext)
        DiagLog.i(
            "activity",
            "onCreate sdk=${Build.VERSION.SDK_INT} version=${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE})"
        )
        OpenWaveBridge.nativeInit(OpenWaveHost(applicationContext), applicationContext)
        super.onCreate(savedInstanceState)
        applySystemBars(true)
        // The WebView is not resized by the IME on this window mode; when the keyboard goes away
        // (system Back, hide button, blur) clear the focused field so the mobile shell restores
        // the dock player and tab bar.
        ViewCompat.setOnApplyWindowInsetsListener(window.decorView) { _, insets ->
            val shown = insets.isVisible(WindowInsetsCompat.Type.ime())
            if (keyboardShown && !shown) {
                OpenWaveBridge.nativeOnKeyboardHidden()
            }
            keyboardShown = shown
            insets
        }
        onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() {
                // Back closes the soft keyboard before it reaches the app router.
                val imm = getSystemService(Context.INPUT_METHOD_SERVICE)
                    as android.view.inputmethod.InputMethodManager
                if (imm.isAcceptingText) {
                    imm.hideSoftInputFromWindow(window.decorView.windowToken, 0)
                    currentFocus?.clearFocus()
                    OpenWaveBridge.nativeOnKeyboardBack()
                    return
                }
                OpenWaveBridge.nativeOnBackPressed()
            }
        })
        handleIntent(intent)
        OpenWaveNetworkMonitor.ensureRegistered(applicationContext)
        // Android 13+: the media notification of the foreground playback service needs this.
        if (Build.VERSION.SDK_INT >= 33) {
            val perm = android.Manifest.permission.POST_NOTIFICATIONS
            if (checkSelfPermission(perm) != PackageManager.PERMISSION_GRANTED) {
                requestPermissions(arrayOf(perm), 1001)
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        DiagLog.i("activity", "onNewIntent action=${intent.action ?: ""}")
        handleIntent(intent)
    }

    override fun onStart() {
        super.onStart()
        DiagLog.i("activity", "onStart")
    }

    override fun onResume() {
        super.onResume()
        isForeground = true
        DiagLog.i("activity", "onResume")
        OpenWaveNetworkMonitor.ensureRegistered(applicationContext)
        OpenWavePlaybackService.active?.onAppForeground()
        // C7: retry a background-refused dataSync service start and resume a blocked queue.
        OpenWaveBridge.nativeOnAppForeground()
    }

    override fun onPause() {
        isForeground = false
        DiagLog.i("activity", "onPause")
        OpenWavePlaybackService.active?.onAppBackground()
        OpenWaveBridge.nativeOnAppBackground()
        super.onPause()
    }

    override fun onStop() {
        DiagLog.i("activity", "onStop")
        DiagLog.flush()
        super.onStop()
    }

    override fun onDestroy() {
        DiagLog.i("activity", "onDestroy")
        isForeground = false
        if (current === this) current = null
        DiagLog.flush()
        super.onDestroy()
    }

    /**
     * Deep links (`openwave://...`) and share-sheet sends. Text goes to Rust, which routes invites,
     * share links, and music-service URLs (import dialog); shared audio files are copied into the
     * app's private storage first, since content URIs are not readable by Rust/lofty.
     */
    private fun handleIntent(intent: Intent?) {
        if (intent == null) return
        when (intent.action) {
            Intent.ACTION_VIEW -> intent.data?.let {
                OpenWaveBridge.nativeOnIntentText(it.toString())
            }
            Intent.ACTION_SEND -> {
                val type = intent.type ?: ""
                if (type.startsWith("text/")) {
                    intent.getStringExtra(Intent.EXTRA_TEXT)?.let {
                        OpenWaveBridge.nativeOnIntentText(it)
                    }
                } else if (type.startsWith("audio/")) {
                    val uri: Uri? = if (Build.VERSION.SDK_INT >= 33) {
                        intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
                    } else {
                        @Suppress("DEPRECATION")
                        intent.getParcelableExtra(Intent.EXTRA_STREAM) as? Uri
                    } ?: intent.clipData?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.uri
                    if (uri != null) {
                        Thread {
                            val arr = JSONArray()
                            copyToImports(uri)?.let { arr.put(it.absolutePath) }
                            if (arr.length() > 0) {
                                OpenWaveBridge.nativeOnSharedFiles(arr.toString())
                            }
                        }.start()
                    }
                }
            }
        }
    }

    /** SAF picker for `platform::file_dialog::pick_file/pick_files`. Called on the main thread. */
    fun openDocument(requestId: Long, mode: String, mimeTypes: Array<String>) {
        pendingRequestId = requestId
        pendingMode = mode
        pendingSaveSource = null
        val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE)
            type = "*/*"
            putExtra(Intent.EXTRA_MIME_TYPES, mimeTypes)
            if (mode == "files") putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
        }
        try {
            filePicker.launch(intent)
        } catch (e: Exception) {
            Log.e("OpenWave", "cannot launch open document", e)
            finishOpen(emptyList())
        }
    }

    /** SAF tree picker used by the downloads export to write several files into one folder. */
    fun saveIntoFolder(requestId: Long, files: JSONArray) {
        pendingFolderRequestId = requestId
        pendingFolderFiles = files
        try {
            folderPicker.launch(null)
        } catch (e: Exception) {
            Log.e("OpenWave", "cannot launch folder picker", e)
            onFolderPickerResult(null)
        }
    }

    private fun onFolderPickerResult(treeUri: Uri?) {
        val rid = pendingFolderRequestId
        val files = pendingFolderFiles
        pendingFolderRequestId = 0
        pendingFolderFiles = null
        if (treeUri == null || files == null) {
            OpenWaveBridge.nativeOnPlatformResult(rid, "false")
            return
        }
        Thread {
            var ok = true
            try {
                val resolver = contentResolver
                val treeDocId = DocumentsContract.getTreeDocumentId(treeUri)
                val parent = DocumentsContract.buildDocumentUriUsingTree(treeUri, treeDocId)
                val existing = mutableSetOf<String>()
                val children = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, treeDocId)
                resolver.query(
                    children,
                    arrayOf(DocumentsContract.Document.COLUMN_DISPLAY_NAME),
                    null, null, null
                )?.use { c ->
                    while (c.moveToNext()) c.getString(0)?.let { existing.add(it) }
                }
                for (i in 0 until files.length()) {
                    val f = files.getJSONObject(i)
                    val name = uniqueName(f.optString("name", "track"), existing)
                    existing.add(name)
                    val mime = f.optString("mime", "application/octet-stream")
                    val source = File(f.optString("source"))
                    val doc = DocumentsContract.createDocument(resolver, parent, mime, name)
                    if (doc == null) {
                        ok = false
                        continue
                    }
                    try {
                        val out = resolver.openOutputStream(doc)
                            ?: throw IllegalStateException("no output stream")
                        out.use { output ->
                            source.inputStream().use { input -> input.copyTo(output) }
                        }
                    } catch (e: Exception) {
                        Log.e("OpenWave", "cannot write $name", e)
                        ok = false
                    }
                }
            } catch (e: Exception) {
                Log.e("OpenWave", "cannot save into folder", e)
                ok = false
            }
            OpenWaveBridge.nativeOnPlatformResult(rid, if (ok) "true" else "false")
        }.start()
    }

    private fun uniqueName(wanted: String, existing: Set<String>): String {
        if (wanted !in existing) return wanted
        val dot = wanted.lastIndexOf('.')
        val stem = if (dot > 0) wanted.substring(0, dot) else wanted
        val ext = if (dot > 0) wanted.substring(dot) else ""
        var n = 1
        while (true) {
            val candidate = "$stem ($n)$ext"
            if (candidate !in existing) return candidate
            n++
        }
    }

    /** SAF create-document picker for `platform::file_dialog::save_bytes`. */
    fun createDocument(requestId: Long, mime: String, name: String, source: String) {
        pendingRequestId = requestId
        pendingMode = "save"
        pendingSaveSource = source
        val intent = Intent(Intent.ACTION_CREATE_DOCUMENT).apply {
            addCategory(Intent.CATEGORY_OPENABLE)
            type = if (mime.isNotEmpty()) mime else "application/octet-stream"
            putExtra(Intent.EXTRA_TITLE, name)
        }
        try {
            filePicker.launch(intent)
        } catch (e: Exception) {
            Log.e("OpenWave", "cannot launch create document", e)
            DiagLog.e("host", "create_document_failed", e)
            finishSave(null)
        }
    }

    private fun onFilePickerResult(resultCode: Int, data: Intent?) {
        if (pendingMode == "save") {
            val uri = if (resultCode == Activity.RESULT_OK) data?.data else null
            finishSave(uri)
            return
        }
        if (resultCode != Activity.RESULT_OK || data == null) {
            finishOpen(emptyList())
            return
        }
        val uris = mutableListOf<Uri>()
        val clip = data.clipData
        if (clip != null) {
            for (i in 0 until clip.itemCount) clip.getItemAt(i).uri?.let(uris::add)
        } else {
            data.data?.let(uris::add)
        }
        finishOpen(uris)
    }

    private fun finishOpen(uris: List<Uri>) {
        val rid = pendingRequestId
        pendingRequestId = 0
        if (uris.isEmpty()) {
            OpenWaveBridge.nativeOnPlatformResult(rid, "[]")
            return
        }
        Thread {
            val paths = JSONArray()
            for (uri in uris) {
                copyToImports(uri)?.let { paths.put(it.absolutePath) }
            }
            OpenWaveBridge.nativeOnPlatformResult(rid, paths.toString())
        }.start()
    }

    /** Content URIs are not filesystem paths for Rust (lofty/local playback), so copy into the app. */
    private fun copyToImports(uri: Uri): File? {
        return try {
            var name = "picked"
            contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
                ?.use { cursor ->
                    if (cursor.moveToFirst()) {
                        val n = cursor.getString(0)
                        if (!n.isNullOrBlank()) name = n
                    }
                }
            val safe = name.replace(Regex("[^A-Za-z0-9._-]"), "_").take(96).ifEmpty { "picked" }
            val dir = File(filesDir, "OpenWave/imports").apply { mkdirs() }
            val dest = File(dir, "${System.currentTimeMillis()}_$safe")
            contentResolver.openInputStream(uri)?.use { input ->
                dest.outputStream().use { out -> input.copyTo(out) }
            } ?: return null
            dest
        } catch (e: Exception) {
            Log.e("OpenWave", "cannot copy picked document", e)
            null
        }
    }

    private fun finishSave(uri: Uri?) {
        val rid = pendingRequestId
        val source = pendingSaveSource
        pendingRequestId = 0
        pendingSaveSource = null
        if (uri == null || source == null) {
            DiagLog.w("host", "save_file_cancelled")
            OpenWaveBridge.nativeOnPlatformResult(rid, "false")
            return
        }
        Thread {
            val ok = try {
                File(source).inputStream().use { input ->
                    contentResolver.openOutputStream(uri)?.use { out -> input.copyTo(out) }
                        ?: throw IllegalStateException("no output stream")
                }
                true
            } catch (e: Exception) {
                Log.e("OpenWave", "cannot save document", e)
                DiagLog.e("host", "save_file_write_failed", e)
                false
            }
            if (ok) DiagLog.i("host", "save_file_ok") else DiagLog.w("host", "save_file_failed")
            if (ok) {
                try {
                    File(source).delete()
                } catch (_: Exception) {
                }
            }
            OpenWaveBridge.nativeOnPlatformResult(rid, if (ok) "true" else "false")
        }.start()
    }

    companion object {
        @Volatile
        var current: MainActivity? = null
        @Volatile
        var isForeground: Boolean = false
    }
}

/**
 * JNI boundary for OpenWave's Rust `player::engine` and `player::media_keys`.
 *
 * Rust -> Kotlin: `sendCommand(context, json)` starts/forwards commands to the playback service.
 * Kotlin -> Rust: `nativeOnEngineEvent` (same JSON event schema as desktop `assets/audio.js`) and
 * `nativeOnMediaKey` (next/previous from the MediaSession wrapper, routed to OpenWave's controller).
 */
object OpenWaveBridge {
    init {
        // The playback service can be started in a cold process before MainActivity/WryActivity
        // runs its static initializer; native methods need libmain loaded in either case.
        System.loadLibrary("main")
    }

    @JvmStatic
    external fun nativeInit(host: Any, context: Context)

    @JvmStatic
    external fun nativeOnEngineEvent(json: String)

    @JvmStatic
    external fun nativeOnMediaKey(key: String)

    @JvmStatic
    external fun nativeOnPlatformResult(requestId: Long, json: String)

    @JvmStatic
    external fun nativeOnIntentText(text: String)

    @JvmStatic
    external fun nativeOnSharedFiles(json: String)

    @JvmStatic
    external fun nativeOnBackPressed()

    @JvmStatic
    external fun nativeOnKeyboardBack()

    @JvmStatic
    external fun nativeOnKeyboardHidden()

    @JvmStatic
    external fun nativeOnNetworkState(json: String)

    @JvmStatic
    external fun nativeOnDownloadServiceBlocked()

    @JvmStatic
    external fun nativeOnAppForeground()

    @JvmStatic
    external fun nativeOnAppBackground()

    @JvmStatic
    external fun nativeOnDownloadAction(action: String)
}

/** Instance methods Rust calls through a global reference captured in `nativeInit`. */
class OpenWaveHost(private val appContext: Context) {
    fun dispatchCommand(context: Context, json: String) {
        val app = context.applicationContext
        val service = OpenWavePlaybackService.active
        if (service != null) {
            Handler(Looper.getMainLooper()).post { service.handleCommand(json) }
        } else {
            // Commands travel through the in-process queue, never through Intent extras:
            // the exported MediaSessionService must stay safe for external media controllers.
            OpenWavePlaybackService.queuePendingCommand(json)
            val name = try { JSONObject(json).optString("c") } catch (_: Exception) { "" }
            // Config-only commands wait in the queue until playback actually needs the service.
            if (name == "fx" || name == "viz" || name == "meta" || name == "fade_cancel") return
            val intent = Intent(app, OpenWavePlaybackService::class.java)
            try {
                app.startService(intent)
            } catch (e: IllegalStateException) {
                // Background restriction: only a foreground service start is allowed here.
                try {
                    if (Build.VERSION.SDK_INT >= 26) {
                        app.startForegroundService(intent)
                    } else {
                        throw e
                    }
                } catch (e2: Exception) {
                    Log.e("OpenWave", "cannot start playback service from background", e2)
                }
            } catch (e: Exception) {
                Log.e("OpenWave", "cannot start playback service", e)
            }
        }
    }

    /** Platform services for the Rust `platform` module: open URL, clipboard, SAF file pickers. */
    fun platformCall(requestId: Long, action: String, payload: String) {
        Handler(Looper.getMainLooper()).post {
            try {
                if (action != "logPcDownload" && action != "downloadService" &&
                    action != "freeSpace" && action != "appState" && action != "diagLog"
                ) {
                    DiagLog.i("host", "platformCall $action${if (requestId > 0) " request=$requestId" else ""}")
                }
                when (action) {
                    "openUrl" -> {
                        val intent = Intent(Intent.ACTION_VIEW, Uri.parse(payload))
                        intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                        appContext.startActivity(intent)
                    }
                    "clipboardWrite" -> {
                        val cm = appContext.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                        cm.setPrimaryClip(ClipData.newPlainText("OpenWave", payload))
                    }
                    "clipboardRead" -> {
                        val cm = appContext.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                        val text = cm.primaryClip?.let { clip ->
                            if (clip.itemCount > 0) clip.getItemAt(0).coerceToText(appContext)?.toString() else null
                        }
                        val out = JSONObject()
                        if (text != null) out.put("text", text) else out.put("text", JSONObject.NULL)
                        OpenWaveBridge.nativeOnPlatformResult(requestId, out.toString())
                    }
                    "pickFile" -> {
                        val obj = JSONObject(payload)
                        val mode = obj.optString("mode", "file")
                        val arr = obj.optJSONArray("mimeTypes")
                        val mimes = mutableListOf<String>()
                        if (arr != null) {
                            for (i in 0 until arr.length()) {
                                val m = arr.optString(i)
                                if (m.isNotEmpty()) mimes.add(m)
                            }
                        }
                        if (mimes.isEmpty()) mimes.add("*" + "/" + "*")
                        val activity = MainActivity.current
                        if (activity != null) {
                            activity.openDocument(requestId, mode, mimes.toTypedArray())
                        } else {
                            OpenWaveBridge.nativeOnPlatformResult(requestId, "[]")
                        }
                    }
                    "saveFile" -> {
                        val obj = JSONObject(payload)
                        val mime = obj.optString("mime", "application/octet-stream")
                        val name = obj.optString("name", "file")
                        val source = obj.optString("source", "")
                        val activity = MainActivity.current
                        if (activity != null && source.isNotEmpty()) {
                            activity.createDocument(requestId, mime, name, source)
                        } else {
                            OpenWaveBridge.nativeOnPlatformResult(requestId, "false")
                        }
                    }
                    "saveIntoFolder" -> {
                        val obj = JSONObject(payload)
                        val files = obj.optJSONArray("files")
                        val activity = MainActivity.current
                        if (activity != null && files != null && files.length() > 0) {
                            activity.saveIntoFolder(requestId, files)
                        } else {
                            OpenWaveBridge.nativeOnPlatformResult(requestId, "false")
                        }
                    }
                    "minimize" -> {
                        MainActivity.current?.moveTaskToBack(true)
                    }
                    "systemBars" -> {
                        val obj = JSONObject(payload)
                        val dark = obj.optBoolean("dark", true)
                        MainActivity.current?.applySystemBars(dark)
                    }
                    "wipePlayback" -> {
                        DiagLog.i("host", "wipePlayback")
                        OpenWavePlaybackService.active?.wipeAndStop()
                        OpenWaveDownloadService.stopNow(appContext)
                        appContext.getSharedPreferences("openwave_playback", Context.MODE_PRIVATE)
                            .edit().clear().commit()
                        try {
                            android.webkit.WebStorage.getInstance().deleteAllData()
                            android.webkit.CookieManager.getInstance().removeAllCookies(null)
                        } catch (_: Throwable) {
                        }
                    }
                    "freeSpace" -> {
                        val obj = JSONObject(payload)
                        val path = obj.optText("path").ifEmpty { appContext.filesDir.absolutePath }
                        val free = try {
                            android.os.StatFs(path).availableBytes
                        } catch (_: Throwable) {
                            appContext.filesDir.usableSpace
                        }
                        OpenWaveBridge.nativeOnPlatformResult(requestId, free.toString())
                    }
                    "logPcDownload" -> {
                        val obj = JSONObject(payload)
                        val line =
                            "pc_download event=${obj.optText("event")} offset=${obj.optLong("offset")} " +
                                "total=${obj.optLong("total")} id=${obj.optText("id")}"
                        Log.i("OpenWave", line)
                        DiagLog.i("download", line)
                    }
                    "downloadService" -> OpenWaveDownloadService.syncFromEngine(appContext, payload)
                    "diagLog" -> {
                        try {
                            val o = JSONObject(payload)
                            DiagLog.i(o.optString("tag", "rust"), o.optString("line", ""))
                        } catch (_: Throwable) {
                        }
                    }
                    "appState" -> {
                        val out = JSONObject()
                        out.put("activity_foreground", MainActivity.isForeground)
                        out.put("playback_service", OpenWavePlaybackService.active != null)
                        OpenWavePlaybackService.active?.let { out.put("playback", it.stateSnapshot()) }
                        out.put("download_service", OpenWaveDownloadService.active != null)
                        OpenWaveDownloadService.active?.let { out.put("download", it.stateSnapshot()) }
                        OpenWaveBridge.nativeOnPlatformResult(requestId, out.toString())
                    }
                    "requestAudioPermission" -> {
                        val activity = MainActivity.current
                        if (activity != null) {
                            activity.requestAudioPermission(requestId)
                        } else {
                            OpenWaveBridge.nativeOnPlatformResult(requestId, "false")
                        }
                    }
                    "scanQr" -> {
                        val activity = MainActivity.current
                        if (activity != null) {
                            activity.scanQr(requestId)
                        } else {
                            OpenWaveBridge.nativeOnPlatformResult(requestId, "null")
                        }
                    }
                    "deviceInfo" -> {
                        val out = JSONObject()
                        out.put("name", (Build.MANUFACTURER + " " + Build.MODEL).trim())
                        out.put("platform", "android")
                        out.put("android", Build.VERSION.RELEASE ?: "")
                        out.put("sdk", Build.VERSION.SDK_INT)
                        OpenWaveBridge.nativeOnPlatformResult(requestId, out.toString())
                    }
                    else -> Log.w("OpenWave", "unknown platform action: $action")
                }
            } catch (e: Exception) {
                Log.e("OpenWave", "platformCall $action failed", e)
                DiagLog.e("host", "platformCall $action failed", e)
                if (requestId != 0L) {
                    val fallback = if (action == "saveFile") "false" else if (action == "pickFile") "[]" else "{}"
                    OpenWaveBridge.nativeOnPlatformResult(requestId, fallback)
                }
            }
        }
    }
}

/**
 * ExoPlayer has one source at a time; OpenWave's Rust `Queue` owns next/previous. The wrapper
 * advertises and intercepts the skip commands so notification/lock-screen/Bluetooth buttons reach
 * the Rust controller, while transport operations still go straight to ExoPlayer.
 */
class OpenWavePlayer(player: Player) : ForwardingPlayer(player) {
    override fun getAvailableCommands(): Player.Commands =
        super.getAvailableCommands().buildUpon()
            .add(Player.COMMAND_SEEK_TO_NEXT)
            .add(Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM)
            .add(Player.COMMAND_SEEK_TO_PREVIOUS)
            .add(Player.COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM)
            .build()

    override fun isCommandAvailable(command: Int): Boolean =
        getAvailableCommands().contains(command) || super.isCommandAvailable(command)

    override fun seekToNext() {
        OpenWavePlaybackService.active?.beginTransition("media_key_next")
        OpenWaveBridge.nativeOnMediaKey("next")
    }

    override fun seekToNextMediaItem() {
        OpenWavePlaybackService.active?.beginTransition("media_key_next")
        OpenWaveBridge.nativeOnMediaKey("next")
    }

    override fun seekToPrevious() {
        OpenWavePlaybackService.active?.beginTransition("media_key_previous")
        OpenWaveBridge.nativeOnMediaKey("previous")
    }

    override fun seekToPreviousMediaItem() {
        OpenWavePlaybackService.active?.beginTransition("media_key_previous")
        OpenWaveBridge.nativeOnMediaKey("previous")
    }
}

@OptIn(UnstableApi::class)
class OpenWavePlaybackService : MediaSessionService() {
    private var player: ExoPlayer? = null
    private var mediaSession: MediaSession? = null
    private val handler = Handler(Looper.getMainLooper())
    private var generation = 0L
    private var title = ""
    private var artist = ""
    private var album = ""
    private var coverUrl = ""
    private var durationMs = 0L
    private var savedVolume = 0.8f
    private var muted = false
    private var timerRunning = false
    private var audioSessionId = 0
    private var equalizer: Equalizer? = null
    private var bassBoost: BassBoost? = null
    private var presetReverb: PresetReverb? = null
    private var loudness: LoudnessEnhancer? = null
    private var fxConfig: JSONObject? = null
    private var visualizer: Visualizer? = null
    private var visualizerWanted = false
    private var fadeRunnable: Runnable? = null
    private var transitionWakeLock: PowerManager.WakeLock? = null
    private var transitionWifiLock: WifiManager.WifiLock? = null
    private var transitionTimeout: Runnable? = null
    private var appForeground: Boolean = MainActivity.isForeground
    private val prefs by lazy { getSharedPreferences("openwave_playback", MODE_PRIVATE) }

    private val timeTick = object : Runnable {
        override fun run() {
            // UI position updates only while the activity is visible, at 1 Hz (was 4 Hz even in
            // the background). Lock-screen progress comes from the MediaSession itself.
            if (player?.isPlaying == true && appForeground && MainActivity.isForeground) {
                emitTime()
                handler.postDelayed(this, 1000)
            } else {
                timerRunning = false
            }
        }
    }

    fun onAppForeground() {
        appForeground = true
        DiagLog.i("playback", "app_foreground")
        val playing = player?.isPlaying == true
        if (playing && !timerRunning) {
            timerRunning = true
            handler.post(timeTick)
        }
        if (visualizerWanted && playing) startVisualizer()
    }

    fun onAppBackground() {
        appForeground = false
        DiagLog.i("playback", "app_background")
        handler.removeCallbacks(timeTick)
        timerRunning = false
        releaseVisualizer("background")
    }

    /**
     * Short partial-WakeLock + Wi-Fi lock covering background auto-next / media-key dispatch:
     * from `ended` or next/prev until the next `load`/`play`/error arrives, capped at 45 s.
     */
    @Suppress("DEPRECATION")
    fun beginTransition(reason: String) {
        try {
            if (transitionWifiLock == null) {
                val wm = applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager
                transitionWifiLock = wm.createWifiLock(
                    WifiManager.WIFI_MODE_FULL,
                    "openwave:transition",
                ).apply {
                    setReferenceCounted(false)
                    acquire()
                }
            }
            if (transitionWakeLock == null) {
                val pm = getSystemService(Context.POWER_SERVICE) as PowerManager
                transitionWakeLock = pm.newWakeLock(
                    PowerManager.PARTIAL_WAKE_LOCK,
                    "openwave:transition",
                ).apply {
                    setReferenceCounted(false)
                    acquire(TRANSITION_TIMEOUT_MS + 5_000L)
                }
            }
            transitionTimeout?.let { handler.removeCallbacks(it) }
            val timeout = Runnable { endTransition("timeout") }
            transitionTimeout = timeout
            handler.postDelayed(timeout, TRANSITION_TIMEOUT_MS)
            DiagLog.i(
                "playback",
                "transition_lock_acquire reason=$reason timeout_ms=$TRANSITION_TIMEOUT_MS"
            )
        } catch (e: Throwable) {
            Log.w("OpenWave", "cannot acquire transition lock", e)
            DiagLog.w("playback", "transition_lock_failed ${e.javaClass.simpleName}: ${e.message}")
        }
    }

    fun endTransition(reason: String) {
        val timeout = transitionTimeout
        if (timeout != null) handler.removeCallbacks(timeout)
        transitionTimeout = null
        val hadWake = transitionWakeLock != null
        val hadWifi = transitionWifiLock != null
        try { transitionWakeLock?.let { if (it.isHeld) it.release() } } catch (_: Throwable) {}
        transitionWakeLock = null
        try { transitionWifiLock?.let { if (it.isHeld) it.release() } } catch (_: Throwable) {}
        transitionWifiLock = null
        if (hadWake || hadWifi) {
            DiagLog.i(
                "playback",
                "transition_lock_release reason=$reason wifi=$hadWifi wake=$hadWake"
            )
        }
    }

    override fun onCreate() {
        super.onCreate()
        DiagLog.init(applicationContext)
        DiagLog.i("playback", "service_onCreate")
        active = this
        savedVolume = prefs.getFloat("volume", 0.8f).coerceIn(0f, 1f)
        muted = prefs.getBoolean("muted", false)
        val attrs = AudioAttributes.Builder()
            .setUsage(C.USAGE_MEDIA)
            .setContentType(C.AUDIO_CONTENT_TYPE_MUSIC)
            .build()
        val exo = ExoPlayer.Builder(this).build().apply {
            setAudioAttributes(attrs, true)
            setHandleAudioBecomingNoisy(true)
            setWakeMode(C.WAKE_MODE_NETWORK)
            volume = if (muted) 0f else savedVolume
        }
        player = exo
        val forward = OpenWavePlayer(exo)
        exo.addListener(object : Player.Listener {
            override fun onIsPlayingChanged(isPlaying: Boolean) {
                DiagLog.i("playback", "is_playing=$isPlaying")
                if (isPlaying) {
                    endTransition("playing")
                    ensureAudioSession(exo)
                    if (visualizerWanted && appForeground) startVisualizer()
                    emitState("playing")
                    if (!timerRunning && appForeground) {
                        timerRunning = true
                        handler.post(timeTick)
                    }
                } else {
                    // A fade that was interrupted by a system pause must not leave volume lowered.
                    if (fadeRunnable != null) cancelFade(restore = true)
                    releaseVisualizer("not_playing")
                    if (exo.playbackState == Player.STATE_READY || exo.playbackState == Player.STATE_BUFFERING) {
                        emitState(if (exo.playWhenReady) "buffering" else "paused")
                    }
                    handler.removeCallbacks(timeTick)
                    timerRunning = false
                }
            }

            override fun onPlaybackStateChanged(playbackState: Int) {
                val name = when (playbackState) {
                    Player.STATE_IDLE -> "idle"
                    Player.STATE_BUFFERING -> "buffering"
                    Player.STATE_READY -> "ready"
                    Player.STATE_ENDED -> "ended"
                    else -> "state_$playbackState"
                }
                DiagLog.i("playback", "playback_state=$name")
                when (playbackState) {
                    Player.STATE_BUFFERING -> emitState("buffering")
                    Player.STATE_READY -> {
                        ensureAudioSession(exo)
                        emitTime()
                        if (exo.isPlaying) emitState("playing")
                    }
                    Player.STATE_ENDED -> {
                        beginTransition("ended")
                        emitTime()
                        emitState("ended")
                    }
                    else -> {}
                }
            }

            override fun onPlayerError(error: PlaybackException) {
                Log.e("OpenWave", "playback error: ${error.errorCodeName}", error)
                DiagLog.e("playback", "player_error ${error.errorCodeName}", error)
                endTransition("player_error")
                emitError(0)
            }
        })
        val launchIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val pending = PendingIntent.getActivity(
            this,
            0,
            launchIntent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val session = MediaSession.Builder(this, forward)
            .setId("openwave-playback")
            .setSessionActivity(pending)
            .build()
        mediaSession = session
        // Nothing binds to this service through a MediaController (Rust drives the player over
        // JNI and starts the service directly), so register the session explicitly: this is what
        // lets MediaSessionService post the media notification and enter the foreground.
        addSession(session)
        emitVol()
        for (pending in drainPendingCommands()) handleCommand(pending)
    }

    override fun onGetSession(controllerInfo: MediaSession.ControllerInfo): MediaSession? = mediaSession

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        // External controllers use the MediaSession API. Custom JSON commands are only accepted
        // from the in-process queue fed by OpenWaveHost, never from Intent extras.
        return super.onStartCommand(intent, flags, startId)
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        val p = player
        if (p == null || !p.playWhenReady || p.mediaItemCount == 0) stopSelf()
    }

    /** Stop playback, drop the MediaSession and forget persisted playback state ("delete all data"). */
    fun wipeAndStop() {
        endTransition("wipe")
        cancelFade(restore = false)
        releaseVisualizer("wipe")
        releaseEffects()
        try { player?.stop() } catch (_: Throwable) {}
        try { player?.clearMediaItems() } catch (_: Throwable) {}
        try { mediaSession?.release() } catch (_: Throwable) {}
        mediaSession = null
        try { player?.release() } catch (_: Throwable) {}
        player = null
        prefs.edit().clear().commit()
        active = null
        stopSelf()
    }

    override fun onDestroy() {
        DiagLog.i("playback", "service_onDestroy")
        active = null
        endTransition("destroy")
        cancelFade(restore = false)
        handler.removeCallbacksAndMessages(null)
        releaseVisualizer("destroy")
        releaseEffects()
        mediaSession?.release()
        mediaSession = null
        player?.release()
        player = null
        super.onDestroy()
    }

    fun handleCommand(json: String) {
        val exo = player ?: return
        try {
            val cmd = JSONObject(json)
            val commandName = cmd.optString("c")
            if (commandName == "load" || commandName == "play" || commandName == "pause" ||
                commandName == "stop" || commandName == "fade_pause" || commandName == "fade_cancel"
            ) {
                DiagLog.i("playback", "command $commandName")
            }
            when (commandName) {
                "load" -> {
                    endTransition("load")
                    cancelFade(restore = true)
                    generation = cmd.optLong("g", generation)
                    val url = cmd.optText("url")
                    val mime = cmd.optText("mime")
                    val start = cmd.optDouble("start", 0.0)
                    val play = cmd.optBoolean("play", true)
                    val itemBuilder = MediaItem.Builder()
                        .setUri(url)
                        .setMediaId("openwave")
                        .setMediaMetadata(buildMetadata())
                    if (mime.isNotEmpty()) itemBuilder.setMimeType(mime)
                    exo.setMediaItem(
                        itemBuilder.build(),
                        (start * 1000.0).toLong().coerceAtLeast(0L),
                    )
                    exo.prepare()
                    emitTime()
                    if (play) exo.play() else exo.pause()
                }
                "play" -> {
                    endTransition("play")
                    cancelFade(restore = true)
                    exo.play()
                }
                "pause" -> {
                    endTransition("pause")
                    cancelFade(restore = true)
                    exo.pause()
                }
                "stop" -> {
                    endTransition("stop")
                    cancelFade(restore = true)
                    exo.stop()
                    exo.clearMediaItems()
                    emitTime()
                }
                "seek" -> {
                    val pos = cmd.optDouble("pos", 0.0)
                    exo.seekTo((pos * 1000.0).toLong().coerceAtLeast(0L))
                    emitTime()
                }
                "volume" -> {
                    savedVolume = cmd.optDouble("v", savedVolume.toDouble()).toFloat().coerceIn(0f, 1f)
                    prefs.edit().putFloat("volume", savedVolume).apply()
                    if (!muted) exo.volume = savedVolume
                    emitVol()
                }
                "mute" -> {
                    muted = cmd.optBoolean("on", false)
                    prefs.edit().putBoolean("muted", muted).apply()
                    exo.volume = if (muted) 0f else savedVolume
                    emitVol()
                }
                "meta" -> {
                    title = cmd.optText("title")
                    artist = cmd.optText("artist")
                    album = cmd.optText("album")
                    coverUrl = cmd.optText("cover")
                    durationMs = cmd.optLong("duration_ms", 0L)
                }
                "fx" -> {
                    fxConfig = cmd
                    applyFx(cmd)
                }
                "viz" -> {
                    visualizerWanted = cmd.optBoolean("on", false)
                    if (visualizerWanted && appForeground && player?.isPlaying == true) {
                        startVisualizer()
                    } else {
                        releaseVisualizer(if (visualizerWanted) "inactive" else "user_off")
                    }
                }
                "fade_cancel" -> cancelFade(restore = true)
                "fade_pause" -> startFadePause(cmd.optDouble("secs", 4.0))
                else -> {}
            }
        } catch (e: Exception) {
            Log.e("OpenWave", "bad command: $json", e)
        }
    }

    /** Stop a running sleep-timer fade and restore the user's volume. */
    private fun cancelFade(restore: Boolean) {
        val run = fadeRunnable
        if (run != null) handler.removeCallbacks(run)
        fadeRunnable = null
        if (restore) {
            player?.volume = if (muted) 0f else savedVolume
        }
    }

    /** Lower the volume over [secs] seconds, then pause and restore the saved volume. */
    private fun startFadePause(secs: Double) {
        val exo = player ?: return
        cancelFade(restore = true)
        if (secs <= 0.05) {
            exo.pause()
            return
        }
        if (!exo.isPlaying) {
            exo.pause()
            return
        }
        val from = exo.volume.coerceIn(0f, 1f)
        val steps = 20
        val stepMs = maxOf(10L, (secs * 1000.0 / steps).toLong())
        var step = 0
        lateinit var run: Runnable
        run = Runnable {
            if (fadeRunnable !== run) return@Runnable
            val p = player
            if (p == null) {
                fadeRunnable = null
                return@Runnable
            }
            step++
            p.volume = (from * (1f - step.toFloat() / steps)).coerceIn(0f, 1f)
            if (step >= steps) {
                fadeRunnable = null
                p.volume = if (muted) 0f else savedVolume
                p.pause()
                emitVol()
                emitTime()
            } else {
                handler.postDelayed(run, stepMs)
            }
        }
        fadeRunnable = run
        handler.postDelayed(run, stepMs)
    }

    private fun artworkFor(cover: String): Pair<ByteArray?, Uri?> {
        if (cover.isEmpty()) return null to null
        if (cover.startsWith("owcover:")) {
            val hash = cover.removePrefix("owcover:")
            if (Regex("[0-9a-fA-F]{16}").matches(hash)) {
                val file = File(File(filesDir, "OpenWave/covers"), "$hash.jpg")
                if (file.isFile) {
                    try {
                        val bytes = file.readBytes()
                        if (bytes.isNotEmpty()) return bytes to null
                    } catch (e: Throwable) {
                        Log.w("OpenWave", "cannot read cover $hash", e)
                    }
                }
            }
            return null to null
        }
        if (cover.startsWith("http://") || cover.startsWith("https://")) {
            return null to Uri.parse(cover)
        }
        return null to null
    }

    private fun buildMetadata(): MediaMetadata {
        val b = MediaMetadata.Builder()
        if (title.isNotEmpty()) b.setTitle(title)
        if (artist.isNotEmpty()) b.setArtist(artist)
        if (album.isNotEmpty()) b.setAlbumTitle(album)
        if (durationMs > 0L) b.setDurationMs(durationMs)
        val (data, uri) = artworkFor(coverUrl)
        if (data != null) {
            b.setArtworkData(data, MediaMetadata.PICTURE_TYPE_FRONT_COVER)
        } else if (uri != null) {
            b.setArtworkUri(uri)
        }
        return b.build()
    }

    /** ExoPlayer creates its audio session lazily; attach effects as soon as it exists. */
    private fun ensureAudioSession(exo: ExoPlayer) {
        val sid = try { exo.audioSessionId } catch (_: Throwable) { 0 }
        if (sid <= 0 || sid == audioSessionId) return
        audioSessionId = sid
        initEffects()
        if (visualizerWanted) {
            releaseVisualizer("audio_session")
            if (appForeground && player?.isPlaying == true) startVisualizer()
        }
    }

    private fun initEffects() {
        val sid = audioSessionId
        if (sid <= 0) return
        releaseEffects()
        equalizer = try { Equalizer(0, sid) } catch (e: Throwable) {
            Log.w("OpenWave", "equalizer unavailable", e); null
        }
        bassBoost = try { BassBoost(0, sid) } catch (e: Throwable) {
            Log.w("OpenWave", "bass boost unavailable", e); null
        }
        presetReverb = try { PresetReverb(0, sid) } catch (e: Throwable) {
            Log.w("OpenWave", "reverb unavailable", e); null
        }
        loudness = try { LoudnessEnhancer(sid) } catch (e: Throwable) {
            Log.w("OpenWave", "loudness enhancer unavailable", e); null
        }
        fxConfig?.let { applyFx(it) }
    }

    private fun releaseEffects() {
        for (fx in listOf<android.media.audiofx.AudioEffect?>(equalizer, bassBoost, presetReverb, loudness)) {
            try { fx?.enabled = false } catch (_: Throwable) {}
            try { fx?.release() } catch (_: Throwable) {}
        }
        equalizer = null
        bassBoost = null
        presetReverb = null
        loudness = null
    }

    private fun eqGainAt(freqHz: Double, gains: IntArray): Double {
        val freqs = doubleArrayOf(32.0, 64.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0)
        if (freqHz <= freqs[0]) return gains[0].toDouble()
        for (i in 1 until freqs.size) {
            if (freqHz <= freqs[i]) {
                val span = kotlin.math.ln(freqs[i] / freqs[i - 1])
                val t = if (span > 0.0) kotlin.math.ln(freqHz / freqs[i - 1]) / span else 0.0
                return gains[i - 1] + (gains[i] - gains[i - 1]) * t
            }
        }
        return gains[gains.size - 1].toDouble()
    }

    private fun applyFx(cmd: JSONObject) {
        val speed = cmd.optDouble("speed", 1.0).toFloat().coerceIn(0.5f, 2.0f)
        val shift = cmd.optDouble("shift", 0.0)
        // Rust sends the absolute pitch factor matching Desktop semantics (speed * 2^(shift/12)):
        // ExoPlayer's time-stretch keeps pitch constant, so the factor must include speed.
        val pitchFactor = if (cmd.has("pitch_param") && !cmd.isNull("pitch_param")) {
            cmd.optDouble("pitch_param", speed.toDouble())
        } else {
            speed * 2.0.pow(shift / 12.0)
        }
        val pitch = pitchFactor.toFloat().coerceIn(0.25f, 4.0f)
        Log.i("OpenWave", String.format(java.util.Locale.US, "fx speed=%.3f pitch=%.3f", speed, pitch))
        try {
            player?.playbackParameters = PlaybackParameters(speed, pitch)
        } catch (e: Throwable) {
            Log.w("OpenWave", "cannot apply speed/pitch", e)
        }

        val eqArr = cmd.optJSONArray("eq")
        val gains = IntArray(10) { i -> eqArr?.optInt(i, 0) ?: 0 }
        val hasEq = gains.any { it != 0 }
        equalizer?.let { eq ->
            try {
                eq.enabled = false
                val range = eq.bandLevelRange
                val min = range[0].toInt()
                val max = range[1].toInt()
                for (band in 0 until eq.numberOfBands.toInt()) {
                    val centerHz = eq.getCenterFreq(band.toShort()).toDouble() / 1000.0
                    val db = eqGainAt(centerHz, gains)
                    // Android Equalizer band levels are millibels: +-12 dB = +-1200 mB.
                    val scaled = db * 100.0
                    val level = scaled.toInt().coerceIn(min, max)
                    eq.setBandLevel(band.toShort(), level.toShort())
                }
                eq.enabled = hasEq
            } catch (e: Throwable) {
                Log.w("OpenWave", "equalizer apply failed", e)
            }
        }

        val bass = cmd.optDouble("bass", 0.0)
        bassBoost?.let { bb ->
            try {
                bb.enabled = false
                val strength = ((bass / 12.0) * 1000.0).toInt().coerceIn(0, 1000)
                bb.setStrength(strength.toShort())
                bb.enabled = strength > 0
            } catch (e: Throwable) {
                Log.w("OpenWave", "bass boost apply failed", e)
            }
        }

        val reverbId = cmd.optText("reverb").ifEmpty { "off" }
        val mix = cmd.optDouble("mix", 0.0)
        presetReverb?.let { rv ->
            try {
                rv.enabled = false
                val preset: Short = when (reverbId) {
                    "room" -> PresetReverb.PRESET_SMALLROOM
                    "salon" -> PresetReverb.PRESET_MEDIUMROOM
                    "hall" -> PresetReverb.PRESET_LARGEROOM
                    "cathedral" -> PresetReverb.PRESET_LARGEHALL
                    "plate" -> PresetReverb.PRESET_PLATE
                    else -> PresetReverb.PRESET_NONE
                }
                if (preset != PresetReverb.PRESET_NONE && mix > 0.001) {
                    rv.setPreset(preset)
                    rv.enabled = true
                }
            } catch (e: Throwable) {
                Log.w("OpenWave", "reverb apply failed", e)
            }
        }

        val drive = cmd.optDouble("drive", 0.0)
        val level = cmd.optBoolean("level", false)
        val extraGain = (if (level) 500 else 0) + (drive * 600.0).toInt()
        loudness?.let { le ->
            try {
                le.enabled = false
                le.setTargetGain(extraGain)
                le.enabled = extraGain > 0
            } catch (e: Throwable) {
                Log.w("OpenWave", "loudness apply failed", e)
            }
        }
    }

    private fun startVisualizer() {
        if (visualizer != null) return
        if (!appForeground || !MainActivity.isForeground || player?.isPlaying != true) return
        val sid = when {
            audioSessionId > 0 -> audioSessionId
            else -> try { player?.audioSessionId ?: 0 } catch (_: Throwable) { 0 }
        }
        if (sid <= 0) return
        try {
            @Suppress("DEPRECATION")
            val v = Visualizer(sid)
            val range = Visualizer.getCaptureSizeRange()
            v.captureSize = 512.coerceIn(range[0], range[1])
            v.scalingMode = Visualizer.SCALING_MODE_NORMALIZED
            val listener = object : Visualizer.OnDataCaptureListener {
                override fun onWaveFormDataCapture(visualizer: Visualizer?, waveform: ByteArray?, samplingRate: Int) {}
                override fun onFftDataCapture(visualizer: Visualizer?, fft: ByteArray?, samplingRate: Int) {
                    if (fft == null) return
                    val bins = fft.size / 2
                    if (bins <= 1) return
                    val arr = JSONArray()
                    // Partition the whole non-DC spectrum [1, bins) into 80 contiguous groups and
                    // report each group's peak magnitude (no skipped/odd-bin sampling, no
                    // truncated upper half; groups also cover low capture sizes).
                    val count = 80
                    val usable = bins - 1
                    for (i in 0 until count) {
                        val lo = 1 + (i * usable) / count
                        val hi = (1 + ((i + 1) * usable) / count)
                            .coerceAtLeast(lo + 1)
                            .coerceAtMost(bins)
                        var peak = 0.0
                        for (b in lo until hi) {
                            val re = fft[b * 2].toInt()
                            val im = fft[b * 2 + 1].toInt()
                            val mag = kotlin.math.sqrt((re * re + im * im).toDouble()) / 127.0
                            if (mag > peak) peak = mag
                        }
                        arr.put(peak.coerceIn(0.0, 1.0))
                    }
                    emit(JSONObject().put("t", "viz").put("bars", arr))
                }
            }
            v.setDataCaptureListener(
                listener,
                Visualizer.getMaxCaptureRate() / 2,
                false,
                true,
            )
            v.enabled = true
            visualizer = v
            DiagLog.i("playback", "visualizer_start sid=$sid")
        } catch (e: Throwable) {
            Log.w("OpenWave", "visualizer unavailable", e)
            DiagLog.w("playback", "visualizer_failed ${e.javaClass.simpleName}: ${e.message}")
        }
    }

    private fun releaseVisualizer(reason: String) {
        val v = visualizer ?: return
        visualizer = null
        try { v.enabled = false } catch (_: Throwable) {}
        try { v.release() } catch (_: Throwable) {}
        DiagLog.i("playback", "visualizer_release reason=$reason")
    }

    /** Snapshot for bug reports: playback state, locks, visualizer and service status. */
    fun stateSnapshot(): JSONObject {
        val exo = player
        val state = when (exo?.playbackState) {
            Player.STATE_IDLE -> "idle"
            Player.STATE_BUFFERING -> "buffering"
            Player.STATE_READY -> "ready"
            Player.STATE_ENDED -> "ended"
            else -> "none"
        }
        return JSONObject()
            .put("state", state)
            .put("is_playing", exo?.isPlaying == true)
            .put("play_when_ready", exo?.playWhenReady == true)
            .put("media_items", exo?.mediaItemCount ?: 0)
            .put("generation", generation)
            .put("title", title)
            .put("app_foreground", appForeground)
            .put("visualizer", visualizer != null)
            .put("visualizer_wanted", visualizerWanted)
            .put("transition_wake_lock", transitionWakeLock?.isHeld == true)
            .put("transition_wifi_lock", transitionWifiLock?.isHeld == true)
    }

    private fun emit(obj: JSONObject) {
        OpenWaveBridge.nativeOnEngineEvent(obj.toString())
    }

    private fun emitState(state: String) {
        emit(JSONObject().put("t", "state").put("g", generation).put("s", state))
    }

    private fun emitError(code: Int) {
        emit(JSONObject().put("t", "error").put("g", generation).put("code", code))
    }

    private fun emitVol() {
        emit(JSONObject().put("t", "vol").put("v", savedVolume.toDouble()).put("muted", muted))
    }

    private fun emitTime() {
        val exo = player ?: return
        val durSec = exo.duration
        val dur: Any =
            if (durSec > 0 && durSec != C.TIME_UNSET) durSec / 1000.0 else JSONObject.NULL
        emit(
            JSONObject()
                .put("t", "time")
                .put("g", generation)
                .put("pos", exo.currentPosition / 1000.0)
                .put("dur", dur),
        )
    }

    companion object {
        private const val TRANSITION_TIMEOUT_MS = 45_000L

        @Volatile
        var active: OpenWavePlaybackService? = null
        private val pendingCommands = ArrayDeque<String>()

        @Synchronized
        fun queuePendingCommand(json: String) {
            pendingCommands.addLast(json)
        }

        @Synchronized
        private fun drainPendingCommands(): List<String> {
            val out = pendingCommands.toList()
            pendingCommands.clear()
            return out
        }
    }
}
