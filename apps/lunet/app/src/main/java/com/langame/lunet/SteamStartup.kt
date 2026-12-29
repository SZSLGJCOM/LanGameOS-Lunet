package com.langame.lunet

import java.io.File
import java.io.IOException
import java.io.RandomAccessFile
import java.nio.file.Files
import java.nio.file.attribute.BasicFileAttributes

/**
 * One Steam launch. Xwayland submits a screen-sized buffer even for the tiny
 * updater. Follow only this launch's log additions until the requested UI is ready.
 * Never keep or publish the raw lines (which can include account information).
 */
internal class SteamStartup(
    private val steamDir: File,
    private val game: String? = null,
    setupTool: SteamProtonTool? = null,
    resumeDefault: ((String) -> Boolean)? = null,
) {
    // Only a client-only session accepts new commands from the library.
    val clientDir = steamDir.takeIf { game == null }

    enum class Phase(private val text: () -> String, val timeoutMs: Long = 65_000L) {
        Starting({ HomeUiText.takeoverSteam }, 8_000L),
        Checking({ HomeUiText.takeoverSteamCheck }),
        Downloading({ HomeUiText.takeoverSteamDownload }),
        Extracting({ HomeUiText.takeoverSteamExtract }),
        Installing({ HomeUiText.takeoverSteamInstall }),
        Restarting({ HomeUiText.takeoverSteamRestart }),
        Verifying({ HomeUiText.takeoverSteamVerify }),
        Network({ HomeUiText.takeoverSteamNetwork }),
        Login({ HomeUiText.takeoverSteamLogin }),
        Server({ HomeUiText.takeoverSteamServer }),
        Library({ HomeUiText.takeoverSteamLibrary }),
        Opening({ HomeUiText.takeoverSteamBigPicture }, 8_000L),
        Game({ HomeUiText.takeoverGame }),
        // A shader manifest request can outlast Steam's one-minute connection timeout.
        ShaderCheck({ HomeUiText.takeoverShaderCheck }, 120_000L),
        GameResponse({ HomeUiText.takeoverGame }, 2_000L),
        // Renderers without host export still need a bounded handover after process creation.
        GameProcess({ HomeUiText.takeoverGame }, 15_000L);

        val label: String get() = text()
    }

    data class Progress(val phase: Phase, val percent: Int? = null)

    // Capture offsets before the guest starts, including when the previous run ended mid-update.
    private val bootstrap = LogCursor(File(steamDir, "logs/bootstrap_log.txt"))
    private val login = LogCursor(File(steamDir, "logs/steamui_login.txt"))
    private val html = clientDir?.let { LogCursor(File(it, "logs/steamui_html.txt")) }
    private val console = LogCursor(File(steamDir, "logs/console_log.txt"))
    private var resume = resumeDefault.takeIf { setupTool == null }
    private var nextCheck = 0L
    private var progress: Progress? = null
    private var lastChange = 0L
    private var firstPicture: Long? = null
    private var gameActionSeen = false
    @Volatile private var finished = setupTool != null
    data class Setup(val dir: File, val game: String, val tool: SteamProtonTool, val inherited: Boolean = false)
    private var setup = setupTool?.let { Setup(steamDir, requireNotNull(game), it) }
    private var setupStarted: Long? = null
    private var setupComplete = false

    @Synchronized
    fun takeSetup(): Setup? {
        if (!setupComplete) return null
        return setup.also { setup = null }
    }
    @Volatile var waitingForCredentials = false
        private set
    private var signedIn = false

    fun dismiss() { finished = true }

    /** Called by the session I/O poll. A login prompt or unfamiliar state belongs to Steam. */
    @Synchronized
    fun poll(now: Long, status: String?): Progress? {
        if (finished && signedIn && setup == null && resume == null) return null
        val presented = GuestLaunchStatus.firstPresent(status)
        if (presented && firstPicture == null) firstPicture = now
        // lunet-steam disables host export for the client. lunet-proton restores it
        // for the game. The compositor reports this path only after a successful post.
        if (presented && gameFrame(status)) {
            setup = null
            resume = null
            waitingForCredentials = false
            signedIn = true
            dismiss()
            return null
        }
        if (finished) {
            if (!setupComplete && (setup != null || resume != null && now >= nextCheck)) {
                nextCheck = now + 1000
                console.read { observeProcess(it, now) }
            }
            // Steam can show the form after the player has dismissed the loading screen.
            readLogin { }
            return null
        }
        fun report(phase: Phase, percent: Int? = null) {
            progress = Progress(phase, percent)
            lastChange = now
        }
        bootstrap.read { line ->
            when {
                "Fatal Error" in line || "FatalError" in line -> dismiss()
                // Periodic client update checks continue while Steam launches the game.
                gameActionSeen -> return@read
                "Startup - updater" in line -> report(Phase.Starting)
                "Checking for available update" in line || "Manifest download:" in line -> report(Phase.Checking)
                "Downloading update (" in line -> report(Phase.Downloading, downloadPercent(line))
                "Extracting package" in line -> report(Phase.Extracting)
                "Installing update" in line || "Cleaning up" in line -> report(Phase.Installing)
                "Update complete" in line -> report(Phase.Restarting)
                "Verifying installation" in line -> report(Phase.Verifying)
                "Verification complete" in line -> report(Phase.Starting)
            }
        }
        readLogin { report(it) }
        html?.read { line ->
            if ("CreateMainWindow:" in line) dismiss()
        }
        if (game != null || resume != null) console.read { line ->
            observeProcess(line, now)
            if (game == null) return@read
            if ("Game process removed: AppID $game " in line) dismiss()
            if ("GameAction [AppID $game," in line && " : LaunchApp " in line) {
                gameActionSeen = true
                val action = line.substringAfter(" : LaunchApp ")
                // Steam also emits brief response requests for automatic steps (shader
                // processing, creating the process). A following action clears the wait.
                when {
                    action.startsWith("failed") || action.startsWith("changed task to Failed") -> dismiss()
                    action.startsWith("waiting for user response") -> report(Phase.GameResponse)
                    action.startsWith("changed task to CheckShaderDepotManifest") -> report(Phase.ShaderCheck)
                    action.startsWith("changed task to Completed") -> report(Phase.GameProcess)
                    else -> report(Phase.Game)
                }
            }
        }
        // Missing/changed logs must not trap a usable window behind the cover. In
        // particular, a user may have to select an account or approve Steam Guard.
        val current = progress
        if (current == null) {
            val since = firstPicture ?: return null
            if (now - since >= (if (game == null) 2_000L else 8_000L)) dismiss()
        } else if (now - lastChange >= current.phase.timeoutMs) {
            dismiss()
        }
        if (finished) return null
        if (current?.phase == Phase.Login && now - lastChange >= 5_000L) return Progress(Phase.Server)
        return current ?: Progress(Phase.Starting)
    }

    // The stock runtime can exit before a frame on Android. Only the first
    // launch in a session may complete setup. Ignore helpers and stale exits.
    private fun observeProcess(line: String, now: Long) {
        val added = "Game process added : AppID "
        if (added in line) {
            val id = line.substringAfter(added).substringBefore(' ')
            if (setupStarted != null || game != null && id != game ||
                !SteamClientAction.validAppId(id) || "SteamLinuxRuntime_4-arm64" !in line) {
                setup = null
                resume = null
                return
            }
            if (resume != null) setup = Setup(steamDir, id, SteamProtonTool.Mobile, inherited = true)
            if (setup != null) setupStarted = now
            return
        }
        val candidate = setup ?: return
        val start = setupStarted ?: return
        if ("Game process removed: AppID ${candidate.game} " !in line || setupComplete) return
        setupComplete = now - start < Phase.GameProcess.timeoutMs &&
            (!candidate.inherited || resume?.invoke(candidate.game) == true)
        resume = null
        if (!setupComplete) setup = null
    }

    private fun readLogin(report: (Phase) -> Unit) {
        if (signedIn) return
        login.read { line ->
            if ("SetLoginState: " !in line) return@read
            val state = line.substringAfter("SetLoginState: ").trim()
            waitingForCredentials = state == "WaitingForCredentials - OK"
            when (state) {
                "WaitingForNetwork - OK" -> report(Phase.Network)
                "WaitingForServerResponse - OK" -> report(Phase.Login)
                "WaitingForLibraryReady - OK" -> report(Phase.Library)
                "Success - OK" -> {
                    signedIn = true
                    report(if (game == null) Phase.Opening else Phase.Game)
                }
                else -> dismiss()
            }
        }
    }

    private fun gameFrame(status: String?): Boolean {
        val frame = status?.substringBefore('\n')?.substringAfter(" running frames=", "") ?: return false
        return frame.contains(" path=host-export ")
    }

    private fun downloadPercent(line: String): Int? {
        val numbers = line.substringAfter("Downloading update (").substringBefore(" KB)").replace(",", "")
        val done = numbers.substringBefore(" of ").toIntOrNull() ?: return null
        val total = numbers.substringAfter(" of ", "").toIntOrNull() ?: return null
        if (total <= 0 || done !in 0..total) return null
        return (100L * done / total).toInt()
    }

    private class LogCursor(private val file: File) {
        private var previous = attributes()
        private var offset = previous?.size() ?: 0L
        private var tailHash: Int? = null

        private fun attributes() = try {
            Files.readAttributes(file.toPath(), BasicFileAttributes::class.java)
        } catch (_: IOException) {
            null // Files only appear when their particular part of the client starts.
        }

        fun read(accept: (String) -> Unit) {
            val attrs = attributes() ?: return
            val size = attrs.size()
            if (size < offset || previous?.fileKey() != attrs.fileKey()) {
                offset = 0L
                tailHash = null
            }
            previous = attrs
            if (!attrs.isRegularFile || size == offset) return
            try {
                RandomAccessFile(file, "r").use { input ->
                    // fileKey can be null. A log can also be truncated and grow past
                    // the old offset between polls. Keep only a hash of the seam.
                    if (tailHash != null && tailHash != fingerprint(input)) offset = 0L
                    val start = maxOf(offset, size - 32 * 1024)
                    val bytes = ByteArray((size - start).toInt())
                    input.seek(start)
                    input.readFully(bytes)
                    // Read an unfinished line again with its continuation on the next tick.
                    val end = bytes.lastIndexOf('\n'.code.toByte()) + 1
                    if (end == 0) return
                    offset = start + end
                    tailHash = fingerprint(input)
                    String(bytes, 0, end, Charsets.UTF_8).lineSequence().forEach(accept)
                }
            } catch (_: IOException) {
                return // A concurrent rotate/truncate will be picked up on the next poll.
            }
        }

        private fun fingerprint(input: RandomAccessFile): Int {
            val tail = ByteArray(minOf(64L, offset).toInt())
            input.seek(offset - tail.size)
            input.readFully(tail)
            return tail.contentHashCode()
        }
    }
}
