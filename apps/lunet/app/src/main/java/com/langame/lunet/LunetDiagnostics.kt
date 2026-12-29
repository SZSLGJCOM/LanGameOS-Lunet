package com.langame.lunet

import android.app.Application
import android.content.Context
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.util.Log
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.time.ZoneId
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong

internal object DiagnosticNative {
    init { System.loadLibrary("lunet_core") }
    @JvmStatic external fun initialize(root: String, version: String): Boolean
    @JvmStatic external fun capture(draft: ByteArray, fatal: Boolean): Boolean
    @JvmStatic external fun record(event: ByteArray): Boolean
    @JvmStatic external fun importExit(draft: ByteArray, key: String): Boolean
    @JvmStatic external fun recover(): Boolean
    @JvmStatic external fun status(): String
    @JvmStatic external fun recordStartup(event: ByteArray): Boolean
    @JvmStatic external fun createPackage(draft: ByteArray): String
    @JvmStatic external fun list(): String
    @JvmStatic external fun read(id: String): String
    @JvmStatic external fun delete(id: String): Boolean
    @JvmStatic external fun clear(): Int
}

class LunetApplication : Application() {
    override fun attachBaseContext(base: Context) {
        super.attachBaseContext(base)
        // Providers and instrumentation can run before Application.onCreate.
        AppLanguages.initialize(this)
    }

    override fun onConfigurationChanged(newConfig: android.content.res.Configuration) {
        super.onConfigurationChanged(newConfig)
        AppLanguages.bind(this)
    }

    override fun onCreate() {
        super.onCreate()
        val processName = getProcessName()
        if (LunetDiagnosticsInit.isCrashProcess(processName)) return
        LocalRuntimeState.bind(this)
        GpuCapabilityProbe.bindNativeLibraryDir(this)
        if (LunetDiagnosticsInit.shouldInitializeDiagnostics(processName)) {
            LunetDiagnostics.initialize(this)
        } else {
            LunetDiagnostics.installRuntimeCrashRecorder(this)
        }
    }
}

/** Process-name checks for diagnostic initialization; does not construct Android Looper. */
internal object LunetDiagnosticsInit {
    const val CRASH_PROCESS = ":crash"

    fun isCrashProcess(processName: String): Boolean =
        processName.endsWith(CRASH_PROCESS)

    fun isRuntimeProcess(processName: String): Boolean =
        processName.endsWith(LocalRuntimeState.PROCESS)

    fun shouldInitializeDiagnostics(processName: String): Boolean =
        !isRuntimeProcess(processName) && !isCrashProcess(processName)
}

/** Process lifetime owner: bounded work, private storage, and no automatic network submission. */
internal object LunetDiagnostics {
    /** Archived Linux sessions a full package carries (newest first). */
    private const val PACKAGE_SESSIONS = 3

    private val worker = ThreadPoolExecutor(1, 1, 0, TimeUnit.MILLISECONDS, ArrayBlockingQueue(8),
        { task -> Thread(task, "Lunet-diagnostics") })
    private val initialized = AtomicBoolean()
    private val warned = AtomicBoolean()
    private val dropped = AtomicLong()
    @Volatile private var ready = false
    @Volatile private var failure: String? = null
    private var context: Context? = null
    private val main = Handler(Looper.getMainLooper())

    /**
     * Lightweight uncaught-exception recorder for the `:runtime` process: avoids opening the main
     * process's diagnostics store while still persisting stack traces for `:runtime` crashes.
     */
    fun installRuntimeCrashRecorder(application: Application) {
        if (!initialized.compareAndSet(false, true)) return
        val outFile = File(application.noBackupFilesDir, "diagnostics/runtime-last-crash.txt")
        val previous = Thread.getDefaultUncaughtExceptionHandler()
        Thread.setDefaultUncaughtExceptionHandler { thread, throwable ->
            var launchedCrashUi = false
            try {
                Log.e("LunetRuntime", "Uncaught exception on ${thread.name}", throwable)
                outFile.parentFile?.mkdirs()
                val tmp = File(outFile.parentFile, "${outFile.name}.tmp")
                val nowMs = System.currentTimeMillis()
                val proc = Application.getProcessName()
                val body = buildString {
                    append("timestampMs=").append(nowMs).append('\n')
                    append("process=").append(proc).append('\n')
                    append("thread=").append(thread.name).append('\n')
                    append(Log.getStackTraceString(throwable))
                }
                tmp.writeText(body, Charsets.UTF_8)
                tmp.renameTo(outFile)
                val report = CrashReportStore.buildExceptionReport(
                    context = application,
                    processName = proc,
                    threadName = thread.name,
                    throwable = throwable,
                    isRuntimeProcess = true,
                    nowMs = nowMs,
                )
                launchedCrashUi = CrashReportStore.recordAndLaunchViewer(application, report)
            } catch (_: Throwable) {
            } finally {
                if (launchedCrashUi) {
                    try { Thread.sleep(150) } catch (_: InterruptedException) {}
                    android.os.Process.killProcess(android.os.Process.myPid())
                    kotlin.system.exitProcess(10)
                } else if (previous != null) {
                    previous.uncaughtException(thread, throwable)
                } else {
                    android.os.Process.killProcess(android.os.Process.myPid())
                    kotlin.system.exitProcess(10)
                }
            }
        }
    }

    fun initialize(application: Application) {
        if (!initialized.compareAndSet(false, true)) return
        context = application.applicationContext
        val previous = Thread.getDefaultUncaughtExceptionHandler()
        Thread.setDefaultUncaughtExceptionHandler { thread, throwable ->
            var launchedCrashUi = false
            try {
                // Shared Rust logger acknowledges a durable write, or returns after 250 ms.
                // Fatal failures before initialization are only recoverable through OS history.
                if (ready) DiagnosticNative.capture(draft("lunet.android", throwable.message
                    ?: throwable.javaClass.simpleName, throwable, "application_error", "fatal"), true)
                val report = CrashReportStore.buildExceptionReport(
                    context = application,
                    processName = Application.getProcessName(),
                    threadName = thread.name,
                    throwable = throwable,
                    isRuntimeProcess = false,
                )
                launchedCrashUi = CrashReportStore.recordAndLaunchViewer(application, report)
            } catch (_: Throwable) {
                dropped.incrementAndGet()
                warn("Fatal diagnostic evidence could not be persisted")
            } finally {
                if (launchedCrashUi) {
                    try { Thread.sleep(150) } catch (_: InterruptedException) {}
                    android.os.Process.killProcess(android.os.Process.myPid())
                    kotlin.system.exitProcess(10)
                } else if (previous != null) {
                    previous.uncaughtException(thread, throwable)
                } else {
                    android.os.Process.killProcess(android.os.Process.myPid())
                    kotlin.system.exitProcess(10)
                }
            }
        }
        enqueue {
            val version = application.packageManager.getPackageInfo(application.packageName, 0).versionName ?: "unknown"
            DiagnosticNative.initialize(application.noBackupFilesDir.resolve("diagnostics").absolutePath, version)
            ready = true
            // First record of this log session after the native start marker: device and settings.
            try { DiagnosticNative.recordStartup(DiagnosticDeviceReport.startupEvent(application)) }
            catch (_: Exception) { dropped.incrementAndGet(); warn("Device report could not be recorded") }
            DiagnosticNative.recover()
            recoverHistory(application)
            // A fresh process has no live session: the last session's logs are complete now.
            maintainLocal(application)
        }
    }

    /**
     * Archives the last Linux session's logs (when no session is live), applies the user's keep
     * counts, ends a finished one-shot enhanced diagnostics, and removes expired share packages.
     * Diagnostics worker.
     */
    private fun maintainLocal(context: Context) {
        val logs = DiagnosticSessionLogs.forApp(context)
        val now = System.currentTimeMillis()
        if (LinuxSessionService.currentHandle() == 0L) logs.archiveLatest(
            kindOf = { endedAt -> SessionKinds.at(context, endedAt) },
            startedAtOf = { endedAt -> SessionKinds.startedAtMs(context, endedAt) },
        )
        logs.retain(DiagnosticKeep.sessions(context), now)
        EnhancedDiagnostics.observe(context)
        sweepShareDirectory(context, now)
    }

    /**
     * For the session owner (see the hook diff for [LinuxSessionService]): the device report at
     * the start of every Linux session, and the one-shot enhanced diagnostics bookkeeping.
     */
    fun sessionStarted(context: Context, handle: Long, kind: String) {
        val application = context.applicationContext
        EnhancedDiagnostics.sessionStarted(application, handle)
        SessionKinds.started(application, kind, System.currentTimeMillis())
        enqueue {
            if (!ready) return@enqueue
            DiagnosticNative.record(DiagnosticDeviceReport.build(application).put("event", "session_device_report")
                .put("sessionKind", kind).put("enhancedDiagnostics", EnhancedDiagnostics.code(EnhancedDiagnostics.state(application)))
                .toString().toByteArray(Charsets.UTF_8))
        }
    }

    /** For the session owner: archive the ended session's logs right away. */
    fun sessionEnded(context: Context, handle: Long) {
        val application = context.applicationContext
        EnhancedDiagnostics.sessionEnded(application, handle)
        enqueue { maintainLocal(application) }
    }

    fun recover() = enqueue {
        check(ready) { uiText(R.string.files_diag_wait) }
        DiagnosticNative.recover()
        context?.let(::recoverHistory)
    }

    fun fault(component: String, message: String, throwable: Throwable? = null) = enqueue {
        if (!ready) return@enqueue
        DiagnosticNative.capture(draft(component, message, throwable), false)
    }

    fun event(component: String, message: String) = enqueue {
        if (!ready) return@enqueue
        DiagnosticNative.record(JSONObject().put("event", "android_event").put("component", component)
            .put("message", boundedText(message, 1024)).toString().toByteArray(Charsets.UTF_8))
    }

    fun availability(): String {
        val lost = dropped.get()
        return when {
            !ready -> uiText(R.string.files_diag_unavailable)
            failure != null || lost > 0 -> uiText(R.string.files_diag_lost, lost)
            Build.VERSION.SDK_INT < 30 -> uiText(R.string.files_diag_legacy)
            else -> uiText(R.string.files_diag_privacy)
        }
    }

    /** [keep]: the user's report keep-count; older reports beyond it are deleted first. */
    fun listReports(keep: Int? = null, done: (Result<LocalDiagnosticReports>) -> Unit) = request(done) {
        var local = readReports()
        val excess = keep?.let { LocalRetention.excess(local.reports.map { it.id to it.createdAtUnixMs }, it, 0, null) }.orEmpty()
        if (excess.isNotEmpty()) {
            excess.forEach { runCatching { DiagnosticNative.delete(it) } }
            local = readReports()
        }
        local
    }

    private fun readReports(): LocalDiagnosticReports {
        val root = JSONObject(DiagnosticNative.list())
        val items = root.getJSONArray("reports")
        return LocalDiagnosticReports(
            reports = (0 until items.length()).map { index ->
                val item = items.getJSONObject(index)
                LocalDiagnosticReport(item.getString("reportId"), item.getLong("createdAtUnixMs"),
                    item.getString("category"), item.getLong("sizeBytes"))
            },
            maxReports = root.getInt("maxReports"),
            retentionDays = root.getInt("retentionDays"),
        )
    }

    class SessionHistory(val logs: List<SessionLog>, val steam: SteamDownloadRecord?)

    /** The Steam summary stays on this screen, outside the archived logs and export. */
    fun sessionHistory(context: Context, done: (Result<SessionHistory>) -> Unit) {
        val application = context.applicationContext
        request(done) {
            maintainLocal(application)
            val logs = DiagnosticSessionLogs.forApp(application).list()
            val steam = GuestRuntimeFiles.defaultSteamDir(application)?.let(SteamDownloadRecord::read)
            SessionHistory(logs, steam)
        }
    }

    fun readSessionLog(context: Context, id: String, done: (Result<List<Pair<String, String>>>) -> Unit) {
        val application = context.applicationContext
        request(done) { DiagnosticSessionLogs.forApp(application).read(id) }
    }

    fun deleteSessionLog(context: Context, id: String, done: (Result<Boolean>) -> Unit) {
        val application = context.applicationContext
        request(done) { DiagnosticSessionLogs.forApp(application).delete(id) }
    }

    /** Applies new keep-counts at once. */
    fun applyKeep(context: Context, done: (Result<Unit>) -> Unit) {
        val application = context.applicationContext
        request(done) {
            DiagnosticSessionLogs.forApp(application).retain(DiagnosticKeep.sessions(application), System.currentTimeMillis())
            val local = readReports()
            LocalRetention.excess(local.reports.map { it.id to it.createdAtUnixMs }, DiagnosticKeep.reports(application, local.maxReports), 0, null)
                .forEach { runCatching { DiagnosticNative.delete(it) } }
        }
    }

    /**
     * The most recent abnormal end of the app process Android recorded (API 30+), within
     * [withinMs], with its triage; system reclaims and crashes are told apart. Null when none.
     */
    fun lastExit(context: Context, withinMs: Long = 7L * 24 * 60 * 60 * 1000, done: (Result<Pair<Long, Triage>?>) -> Unit) {
        val application = context.applicationContext
        request(done) {
            if (Build.VERSION.SDK_INT < 30) return@request null
            val manager = application.getSystemService(android.app.ActivityManager::class.java) ?: return@request null
            val now = System.currentTimeMillis()
            manager.getHistoricalProcessExitReasons(application.packageName, 0, 8)
                .filter { now - it.timestamp <= withinMs }
                .maxByOrNull { it.timestamp }
                ?.let { exit -> DiagnosticTriage.processExit(exit.reason, exit.status)?.let { exit.timestamp to it } }
        }
    }

    /** Redacted report body, exactly what [preparePackage] puts in report.json. */
    fun readReport(id: String, done: (Result<String>) -> Unit) = request(done) { DiagnosticNative.read(id) }

    /** [desktop]: the desktop installer's state, read on the main thread by the caller. */
    fun createPackage(context: Context, desktop: DesktopInstallSummary? = null, done: (Result<LocalDiagnosticReport>) -> Unit) {
        val application = context.applicationContext
        request(done) {
            val item = JSONObject(DiagnosticNative.createPackage(
                DiagnosticDeviceReport.packageDraft(application, System.currentTimeMillis(), desktop)))
            LocalDiagnosticReport(item.getString("reportId"), item.getLong("createdAtUnixMs"),
                item.getString("category"), item.getLong("sizeBytes"))
        }
    }

    fun deleteReport(id: String, done: (Result<Unit>) -> Unit) = request(done) { DiagnosticNative.delete(id); Unit }

    /** Removes local reports, archived session logs and prepared packages; returns both counts. */
    fun clearLocal(context: Context, done: (Result<Pair<Int, Int>>) -> Unit) {
        val application = context.applicationContext
        val directory = DiagnosticShareProvider.shareDirectory(application)
        request(done) {
            val reports = DiagnosticNative.clear()
            val sessions = DiagnosticSessionLogs.forApp(application).clear()
            directory.listFiles()?.forEach { it.delete() }
            reports to sessions
        }
    }

    /** Removes local reports and any package prepared for sharing; returns the report count. */
    fun clearReports(context: Context, done: (Result<Int>) -> Unit) {
        val directory = DiagnosticShareProvider.shareDirectory(context.applicationContext)
        request(done) {
            val removed = DiagnosticNative.clear()
            directory.listFiles()?.forEach { it.delete() }
            removed
        }
    }

    /**
     * Writes the redacted ZIP only now, when the user asked to share or save it. The cache keeps a
     * single package; earlier ones are removed first.
     */
    fun preparePackage(context: Context, report: LocalDiagnosticReport,
        include: Set<String> = DiagnosticPackage.ALL_CATEGORIES, done: (Result<File>) -> Unit) {
        val application = context.applicationContext
        request(done) {
            val body = DiagnosticNative.read(report.id)
            val parsed = JSONObject(body)
            val logs = parsed.optJSONArray("logs") ?: JSONArray()
            val kept = JSONArray()
            val excerpts = (0 until logs.length()).mapNotNull { index ->
                val source = logs.getJSONObject(index)
                val category = source.getString("category")
                if (category !in include) return@mapNotNull null
                kept.put(source)
                val lines = source.getJSONArray("lines")
                category to (0 until lines.length()).map(lines::getString)
            }
            // A category left out is left out of report.json too, not only of sessions/.
            val reportJson = if (kept.length() == logs.length()) body else parsed.put("logs", kept).toString()
            val sessionLogs = DiagnosticSessionLogs.forApp(application)
            val linux = if (DiagnosticPackage.LINUX_SESSIONS in include) {
                sessionLogs.list().take(PACKAGE_SESSIONS).map { it.id to sessionLogs.read(it.id) }
            } else emptyList()
            val zone = ZoneId.systemDefault()
            writePackage(application, report.createdAtUnixMs, DiagnosticPackage.entries(reportJson, excerpts,
                report.createdAtUnixMs, zone, include, linux))
        }
    }

    /** One archived Linux session as its own package. */
    fun prepareSessionPackage(context: Context, log: SessionLog, done: (Result<File>) -> Unit) {
        val application = context.applicationContext
        request(done) {
            val files = DiagnosticSessionLogs.forApp(application).read(log.id)
            if (files.isEmpty()) throw IllegalStateException(uiText(R.string.files_missing_log))
            val now = System.currentTimeMillis()
            writePackage(application, now, DiagnosticPackage.sessionEntries(log.id, files, log.reason, now, ZoneId.systemDefault()))
        }
    }

    /**
     * Second redaction layer, then the ZIP. The share directory keeps a single package; earlier
     * ones are removed first, and [sweepShareDirectory] removes this one after its TTL.
     */
    private fun writePackage(context: Context, createdAtUnixMs: Long, entries: List<Pair<String, String>>): File {
        val directory = DiagnosticShareProvider.shareDirectory(context)
        if (!directory.isDirectory && !directory.mkdirs()) throw java.io.IOException("share directory unavailable")
        directory.listFiles()?.forEach { it.delete() }
        val file = directory.resolve(DiagnosticPackage.fileName(createdAtUnixMs, ZoneId.systemDefault()))
        val temporary = directory.resolve(".${file.name}.tmp")
        try {
            temporary.outputStream().use { DiagnosticPackage.write(DiagnosticPackage.redacted(entries), it) }
            if (!temporary.renameTo(file)) throw java.io.IOException("package rename failed")
        } finally { temporary.delete() }
        return file
    }

    /** Removes prepared packages older than [DiagnosticPackage.SHARE_TTL_MS]. Any thread. */
    fun sweepShareDirectory(context: Context, nowMs: Long = System.currentTimeMillis()) {
        val directory = DiagnosticShareProvider.shareDirectory(context.applicationContext)
        val files = directory.listFiles()?.filter { it.isFile } ?: return
        val stale = DiagnosticPackage.stale(files.map { it.name to it.lastModified() }, nowMs).toSet()
        files.filter { it.name in stale }.forEach { it.delete() }
    }

    /** User-facing reason; native errors are already sanitized Chinese messages. */
    fun reason(failure: Throwable): String = when {
        failure is IllegalStateException && !failure.message.isNullOrBlank() -> failure.message!!
        failure is java.io.IOException -> uiText(R.string.files_write_failed)
        failure is LinkageError -> uiText(R.string.files_component_unavailable)
        else -> uiText(R.string.files_read_failed)
    }

    /** Runs on the single diagnostics worker after pending captures, then reports on the main thread. */
    private fun <T> request(done: (Result<T>) -> Unit, work: () -> T) {
        try {
            worker.execute {
                val result = try {
                    check(ready) { uiText(R.string.files_diag_starting) }
                    Result.success(work())
                } catch (failure: Exception) { Result.failure(failure) }
                catch (failure: LinkageError) { Result.failure(failure) }
                main.post { done(result) }
            }
        } catch (_: RejectedExecutionException) {
            main.post { done(Result.failure(IllegalStateException(uiText(R.string.files_diag_busy)))) }
        }
    }

    internal fun readyForReports() = ready && worker.activeCount == 0 && worker.queue.isEmpty()

    private fun recoverHistory(application: Context) {
        if (Build.VERSION.SDK_INT >= 30) AndroidExitDiagnostics.recover(application) { body, key ->
            DiagnosticNative.importExit(body, key)
        }
    }

    private fun enqueue(action: () -> Unit) {
        try {
            worker.execute {
                try { action(); failure = null }
                catch (failed: Exception) {
                    failure = "capture_failed"
                    dropped.incrementAndGet()
                    Log.w("LunetDiagnostics",
                        "Diagnostic operation failed; evidence remains local when available: " +
                            failed.javaClass.simpleName + ": " + boundedText(failed.message.orEmpty(), 512),
                        failed)
                }
                catch (failed: LinkageError) {
                    failure = "native_unavailable"
                    dropped.incrementAndGet()
                    Log.w("LunetDiagnostics", "Diagnostic native runtime unavailable: " +
                        failed.javaClass.simpleName + ": " + boundedText(failed.message.orEmpty(), 512), failed)
                }
            }
        } catch (_: RejectedExecutionException) {
            dropped.incrementAndGet(); warn("Diagnostic queue full")
        }
    }

    private fun warn(message: String) { if (warned.compareAndSet(false, true)) Log.w("LunetDiagnostics", message) }

    internal fun draft(component: String, message: String, throwable: Throwable? = null,
        category: String = "application_error", severity: String = "error"): ByteArray = JSONObject()
        .put("occurredAtUnixMs", System.currentTimeMillis()).put("category", category).put("severity", severity)
        .put("component", component).put("message", boundedText(message, 4096))
        .put("stackTrace", throwable?.let(::boundedStack) ?: JSONObject.NULL)
        .put("runtime", JSONObject().put("androidApi", Build.VERSION.SDK_INT))
        .toString().toByteArray(Charsets.UTF_8)
}

/** Bounds allocation before serializing; avoids copying arbitrary exception payloads. */
internal fun boundedText(value: String, maximumBytes: Int): String {
    var end = 0
    var bytes = 0
    while (end < value.length) {
        val point = Character.codePointAt(value, end)
        val width = when { point <= 0x7f -> 1; point <= 0x7ff -> 2; point <= 0xffff -> 3; else -> 4 }
        if (bytes + width > maximumBytes) break
        bytes += width; end += Character.charCount(point)
    }
    return value.substring(0, end).map { if (it.isISOControl() && it != '\n' && it != '\t') ' ' else it }.joinToString("")
}

internal fun boundedStack(failure: Throwable): String {
    val result = StringBuilder()
    var current: Throwable? = failure
    repeat(4) {
        val item = current ?: return@repeat
        result.append(item.javaClass.name).append(": ").append(boundedText(item.message.orEmpty(), 512)).append('\n')
        item.stackTrace.take(24).forEach { frame -> result.append("  at ").append(boundedText(frame.toString(), 192)).append('\n') }
        val next = item.cause
        current = if (next === item || next === failure) null else next
    }
    return boundedText(result.toString(), 8192)
}

/** The user's keep-counts for local reports and archived Linux sessions. */
internal object DiagnosticKeep {
    const val PREFS = "diagnostics-keep"
    val REPORT_CHOICES = listOf(10, 20, 32)

    fun reports(context: Context, max: Int = 32): Int =
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getInt("reports", max).coerceIn(1, max)

    fun sessions(context: Context): Int = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        .getInt("sessions", DiagnosticSessionLogs.DEFAULT_KEEP).coerceIn(1, DiagnosticSessionLogs.KEEP_CHOICES.max())

    fun set(context: Context, reports: Int, sessions: Int) {
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putInt("reports", reports).putInt("sessions", sessions).apply()
    }
}
