package com.langame.lunet

import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.os.Process
import java.io.File
import java.nio.file.Files
import java.nio.file.StandardCopyOption

/**
 * Cross-process publication of the local Linux runtime session.
 * In-memory [LinuxSessionService] fields are valid only inside `:runtime`.
 * The app process reads this state through [LocalRuntimeStateProvider]
 * (same-package, versioned path, caller UID checked) or the backing file,
 * and asks the service to stop with [ACTION_STOP]. A stale pid is not live.
 */
internal object LocalRuntimeState {
    const val ACTION_STOP = "com.langame.lunet.action.STOP_LOCAL_RUNTIME"
    const val FILE_NAME = "lunet-runtime-state"
    const val PROCESS = ":runtime"
    const val STOP_TIMEOUT_MS = 8_000L
    private const val POLL_MS = 50L

    const val COL_PROCESS = "process"
    const val COL_PID = "pid"
    const val COL_HANDLE = "handle"
    const val COL_FIRST_PRESENT = "firstPresent"
    const val COL_FAILED = "failed"
    val COLUMNS = arrayOf(COL_PROCESS, COL_PID, COL_HANDLE, COL_FIRST_PRESENT, COL_FAILED)

    @Volatile
    private var appContext: Context? = null

    data class Snapshot(
        val processName: String = "",
        val pid: Int = 0,
        val handle: Long = 0L,
        val firstPresent: Boolean = false,
        val failed: Boolean = false,
    ) {
        fun isLive(pidAlive: (Int) -> Boolean): Boolean =
            handle != 0L && pid != 0 && pidAlive(pid)

        /** Native handles can repeat after process death. Only reuse progress on a live reattach. */
        fun reattached(previous: Snapshot?): Snapshot =
            if (previous != null && handle != 0L && previous.handle == handle &&
                previous.pid == pid && previous.processName == processName) previous else this

        /** Process-wide acceptance can include earlier games. Only this session's own
         * first frame or failure belongs in the published snapshot. */
        fun recordPresentation(error: Boolean): Snapshot =
            copy(firstPresent = firstPresent || !error, failed = failed || error)

        fun toValues(): ContentValues = ContentValues().apply {
            put(COL_PROCESS, processName)
            put(COL_PID, pid)
            put(COL_HANDLE, handle)
            put(COL_FIRST_PRESENT, if (firstPresent) 1 else 0)
            put(COL_FAILED, if (failed) 1 else 0)
        }
    }

    fun bind(context: Context) {
        appContext = context.applicationContext
    }

    fun boundContext(): Context? = appContext

    fun file(context: Context): File = File(context.filesDir, FILE_NAME)

    fun appIdentity(): LocalRuntimeProcess.Identity =
        LocalRuntimeProcess.Identity(LocalRuntimeProcess.APPLICATION_ID)

    fun selfIdentity(): LocalRuntimeProcess.Identity =
        LocalRuntimeProcess.Identity(android.app.Application.getProcessName(), Process.myPid())

    fun encode(snapshot: Snapshot): String = buildString {
        append("process=").append(snapshot.processName).append('\n')
        append("pid=").append(snapshot.pid).append('\n')
        append("handle=").append(snapshot.handle).append('\n')
        append("firstPresent=").append(snapshot.firstPresent).append('\n')
        append("failed=").append(snapshot.failed).append('\n')
    }

    fun parse(text: String): Snapshot? {
        if (text.isBlank()) return null
        val values = mutableMapOf<String, String>()
        for (raw in text.lineSequence()) {
            val line = raw.trim()
            if (line.isEmpty() || line.startsWith("#")) continue
            val eq = line.indexOf('=')
            if (eq <= 0) continue
            values[line.substring(0, eq).trim()] = line.substring(eq + 1).trim()
        }
        if (values.isEmpty()) return null
        return Snapshot(
            processName = values[COL_PROCESS].orEmpty(),
            pid = values[COL_PID]?.toIntOrNull() ?: 0,
            handle = values[COL_HANDLE]?.toLongOrNull() ?: 0L,
            firstPresent = values[COL_FIRST_PRESENT].equals("true", ignoreCase = true),
            failed = values[COL_FAILED].equals("true", ignoreCase = true),
        )
    }

    fun fromValues(values: ContentValues): Snapshot = Snapshot(
        processName = values.getAsString(COL_PROCESS).orEmpty(),
        pid = values.getAsInteger(COL_PID) ?: 0,
        handle = values.getAsLong(COL_HANDLE) ?: 0L,
        firstPresent = intFlag(values, COL_FIRST_PRESENT),
        failed = intFlag(values, COL_FAILED),
    )

    private fun intFlag(values: ContentValues, key: String): Boolean {
        val raw = values.get(key) ?: return false
        return when (raw) {
            is Boolean -> raw
            is Number -> raw.toInt() != 0
            else -> raw.toString().equals("true", ignoreCase = true) || raw.toString() == "1"
        }
    }

    fun write(file: File, snapshot: Snapshot) {
        val parent = file.parentFile ?: return
        parent.mkdirs()
        val tmp = File.createTempFile("runtime-state-", ".tmp", parent)
        try {
            tmp.writeText(encode(snapshot), Charsets.UTF_8)
            // Readers treat a missing file as a stopped session. Never unlink it before replacement.
            Files.move(tmp.toPath(), file.toPath(), StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
        } finally {
            Files.deleteIfExists(tmp.toPath())
        }
    }

    fun read(file: File, pidAlive: (Int) -> Boolean = ::pidAlive): Snapshot? {
        if (!file.isFile) return null
        val snapshot = parse(file.readText(Charsets.UTF_8)) ?: return null
        if (snapshot.handle != 0L && !snapshot.isLive(pidAlive)) return snapshot.copy(handle = 0L)
        return snapshot
    }

    fun pidAlive(pid: Int): Boolean = pid > 0 && File("/proc/$pid").isDirectory

    fun sameAppUid(callingUid: Int, myUid: Int = Process.myUid()): Boolean =
        callingUid == myUid

    fun publish(context: Context, snapshot: Snapshot) {
        val uri = LocalRuntimeStateProvider.uri(context)
        try {
            val updated = context.contentResolver.update(uri, snapshot.toValues(), null, null)
            if (updated <= 0) context.contentResolver.insert(uri, snapshot.toValues())
        } catch (_: Exception) {
            write(file(context), snapshot)
        }
    }

    fun clear(context: Context) {
        val uri = LocalRuntimeStateProvider.uri(context)
        try {
            context.contentResolver.delete(uri, null, null)
        } catch (_: Exception) {
            val target = file(context)
            if (target.exists()) target.delete()
        }
    }

    fun current(context: Context? = appContext, pidAlive: (Int) -> Boolean = ::pidAlive): Snapshot? {
        val ctx = context ?: return null
        val uri = LocalRuntimeStateProvider.uri(ctx)
        try {
            ctx.contentResolver.query(uri, COLUMNS, null, null, null)?.use { cursor ->
                if (!cursor.moveToFirst()) return read(file(ctx), pidAlive)
                val snapshot = Snapshot(
                    processName = cursor.getString(cursor.getColumnIndexOrThrow(COL_PROCESS)).orEmpty(),
                    pid = cursor.getInt(cursor.getColumnIndexOrThrow(COL_PID)),
                    handle = cursor.getLong(cursor.getColumnIndexOrThrow(COL_HANDLE)),
                    firstPresent = cursor.getInt(cursor.getColumnIndexOrThrow(COL_FIRST_PRESENT)) != 0,
                    failed = cursor.getInt(cursor.getColumnIndexOrThrow(COL_FAILED)) != 0,
                )
                return if (snapshot.handle != 0L && !snapshot.isLive(pidAlive)) snapshot.copy(handle = 0L) else snapshot
            }
        } catch (_: Exception) {
            // Fall through to the backing file.
        }
        return read(file(ctx), pidAlive)
    }

    fun publishedHandle(
        inProcessHandle: Long,
        context: Context? = appContext,
        pidAlive: (Int) -> Boolean = ::pidAlive,
    ): Long {
        if (inProcessHandle != 0L) return inProcessHandle
        return current(context, pidAlive)?.takeIf { it.isLive(pidAlive) }?.handle ?: 0L
    }

    fun requestStop(context: Context) {
        context.startService(Intent(context, LinuxSessionService::class.java).setAction(ACTION_STOP))
    }

    fun awaitStopped(
        file: File,
        timeoutMs: Long = STOP_TIMEOUT_MS,
        pidAlive: (Int) -> Boolean = ::pidAlive,
        nowMs: () -> Long = { System.currentTimeMillis() },
        sleepMs: (Long) -> Unit = { Thread.sleep(it) },
    ): Boolean {
        val deadline = nowMs() + timeoutMs
        while (true) {
            val snapshot = read(file, pidAlive)
            if (snapshot == null || !snapshot.isLive(pidAlive)) return true
            if (nowMs() >= deadline) return false
            sleepMs(POLL_MS)
        }
    }
}
