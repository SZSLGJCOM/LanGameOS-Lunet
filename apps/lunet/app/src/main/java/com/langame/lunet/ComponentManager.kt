package com.langame.lunet

import android.content.Context
import android.os.Build
import android.os.SystemClock
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.net.HttpURLConnection
import java.net.InetSocketAddress
import java.net.Proxy
import java.net.URL
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

/**
 * Android side of component management. Every decision (catalog validation, resume offset,
 * Range reply validation, SHA-256, transactional commit, GPU-tier selection) is made in Rust via
 * [ComponentNative]. This class moves bytes from HTTP or debug APK assets on one thread,
 * which the Rust store requires.
 *
 * App storage holds the following configuration files.
 * - `files/components/catalog.json` — component catalog (schema 1, sha256, size, ABI, tiers).
 * - `files/components/sources.json` — `{"sources":{"<key>":"https://..."}}` download bases;
 *   optional `"mirrors":{"<key>":["https://..."]}` tried after the primary base, and optional
 *   `"proxy":"http://host:port"` for these downloads (otherwise the system network settings).
 * - optional `catalog.sig` + `trusted_keys.json` — catalog signature policy (checked in Rust).
 * The UI reports missing configuration before attempting a download.
 */
internal object ComponentManager {
    private val worker: ExecutorService = Executors.newSingleThreadExecutor { r -> Thread(r, "lunet-components") }
    @Volatile private var offlinePublicKey: String? = null

    fun root(context: Context): File = File(context.filesDir, "components")
    fun catalogFile(context: Context): File = File(root(context), "catalog.json")
    fun sourcesFile(context: Context): File = File(root(context), "sources.json")
    /** Detached catalog signature (hex) and trusted public keys; both optional configuration. */
    fun signatureFile(context: Context): File = File(root(context), "catalog.sig")
    fun trustedKeysFile(context: Context): File = File(root(context), "trusted_keys.json")

    /**
     * ABI of the native code actually loaded (the installed lib dir), not the device's first
     * ABI: an x86_64 emulator runs this arm64 APK under translation and must still pick
     * arm64-v8a components.
     */
    fun abi(context: Context): String =
        when (File(context.applicationInfo.nativeLibraryDir).name) {
            "arm64" -> "arm64-v8a"
            "arm" -> "armeabi-v7a"
            "x86_64" -> "x86_64"
            "x86" -> "x86"
            else -> Build.SUPPORTED_ABIS.firstOrNull() ?: ""
        }

    /** Provisioned public keys are never extended by an imported bundle or development key. */
    private fun productKeys(context: Context): JSONArray? {
        val file = trustedKeysFile(context).takeIf { it.isFile }?.let { JSONArray(it.readText()) }
        val keys = DefaultSetupSource.bundledKeys(context)?.let(::JSONArray) ?: return file
        check(keys.length() > 0) { ComponentSetupText.defaultSetupUnsigned }
        if (file != null) for (i in 0 until file.length()) keys.put(file.get(i))
        return keys
    }

    fun hasProductKeys(context: Context): Boolean = (productKeys(context)?.length() ?: 0) > 0

    private fun trustedKeys(context: Context, signed: Boolean): JSONArray? {
        val keys = productKeys(context)
        if (keys != null && keys.length() > 0) return keys
        val dev = DevComponentConfig.trustedKeyHex?.takeIf { signed } ?: return keys
        return JSONArray().put(dev)
    }

    /** One snapshot for management and launch; an invalid imported file never falls back silently. */
    private fun configuration(context: Context): JSONObject =
        OfflineDriverUpdate.extend(context, storedConfiguration(context))

    private fun storedConfiguration(context: Context): JSONObject {
        val setup = File(root(context), "setup.json")
        if (setup.isFile) {
            val raw = setup.inputStream().use(SetupConfigInput::read)
            val base = JSONObject(raw)
            if (!base.isNull("signature") && OfflineComponent.isBundled(base.opt("sources") as? String) &&
                OfflineComponent.isPredecessor(DevComponentConfig.adbAutomation, raw) {
                    context.assets.open(it).use(SetupConfigInput::read)
                }) {
                val next = JSONObject(context.assets.open(DefaultSetupSource.ASSET_PATH).use(SetupConfigInput::read))
                check(OfflineComponent.isBundled(next.getString("sources")) && !next.isNull("signature"))
                return next
            }
            return base
        }
        return JSONObject().apply {
            catalogFile(context).takeIf { it.isFile }?.let { put("catalog", it.readText()) }
            sourcesFile(context).takeIf { it.isFile }?.let { put("sources", it.readText()) }
            signatureFile(context).takeIf { it.isFile }?.let { put("signature", it.readText().trim()) }
        }
    }

    fun configured(context: Context): Boolean = File(root(context), "setup.json").isFile || catalogFile(context).isFile

    fun catalog(context: Context): String? = configuration(context).let {
        if (it.has("catalog")) it.getString("catalog") else null
    }

    fun desktopKit(context: Context): OfflineDesktop? = OfflineDesktop.resolve(context) { storedConfiguration(context) }

    /** The runtime process verifies the same signed kit used by the installer before pinning it. */
    fun desktopLaunchCatalog(context: Context, desktop: OfflineDesktop): String {
        check(desktopStatus(context, desktop).getJSONObject("profiles").getString("desktop") == "ready") {
            uiText(R.string.setup_desktop_first)
        }
        return desktop.setup.getString("catalog")
    }

    private fun request(context: Context, op: String, id: String? = null, setupBundle: String? = null,
                        requireVerified: Boolean = false, offlineKit: JSONObject? = null,
                        desktop: OfflineDesktop? = null,
                        hardwareTier: Boolean = false,
                        extra: (JSONObject) -> Unit = {}): JSONObject {
        val json = JSONObject()
            .put("op", op)
            .put("root", (desktop?.directory ?: root(context)).absolutePath)
            .put("abi", abi(context))
            .put("devHttp", DevComponentConfig.allowDevHttp)
        if (!hardwareTier) DevComponentConfig.devTier(context)?.let { json.put("devTier", it) }
        val config = when {
            desktop != null -> desktop.setup
            setupBundle != null -> JSONObject(setupBundle)
            offlineKit != null -> offlineKit
            id != null && (op == "offset" || op == "install") -> {
                val base = storedConfiguration(context)
                OfflineDriverUpdate.source(context, base, id) ?: base
            }
            else -> configuration(context)
        }
        if (setupBundle != null) json.put("setupBundle", setupBundle)
        else for (key in listOf("catalog", "sources", "signature")) {
            if (config.has(key) && !config.isNull(key)) json.put(key, config.getString(key))
        }
        val signed = config.has("signature") && !config.isNull("signature")
        val offline = OfflineComponent.isBundled(config.opt("sources") as? String)
        val keys = if (op == "importUpdate" || op == "rollbackUpdate") {
            check(!offline) { uiText(R.string.setup_offline_excluded) }
            productKeys(context)
        } else if (offline) {
            val key = OfflineComponent.trustedKey(DevComponentConfig.allowDevHttp, signed) { path ->
                offlinePublicKey ?: context.assets.open(path).use(SetupConfigInput::read).also { offlinePublicKey = it }
            }
            JSONArray().put(key)
        } else trustedKeys(context, signed)
        check(!(requireVerified || desktop != null) || signed && keys != null && keys.length() > 0) { ComponentSetupText.defaultSetupUnsigned }
        keys?.let { json.put("trustedKeys", it.toString()) }
        if (id != null) json.put("id", id)
        // Native refuses a desktop rootfs step that does not fit (`space_insufficient`); other slots ignore it.
        if (op in SPACE_OPS) json.put("freeBytes", context.filesDir.usableSpace)
        extra(json)
        return call(json).apply {
            if (op == "offset") {
                check(offline == has("offlineSha256") && (!offline || !has("url") && !has("urls") && !has("proxy"))) {
                    uiText(R.string.setup_source_changed)
                }
            }
            if (offline && (op == "previewSetup" || op == "status")) {
                if (op == "previewSetup") check(getString("signature") == "verified") { ComponentSetupText.defaultSetupUnsigned }
                put("offline", true)
            }
        }
    }

    /** Run [block] on the component thread; [done] receives the result or the failure message. */
    fun <T> submit(block: () -> T, done: (Result<T>) -> Unit) {
        worker.execute { done(runCatching(block)) }
    }

    fun recover(context: Context): String = request(context, "recover").getString("recovery")

    fun status(context: Context): JSONObject = request(context, "status")

    fun steamProton(context: Context, dir: File, game: String?, operation: String): JSONObject =
        request(context, "steamProton") {
            it.put("steamDir", dir.absolutePath).put("scope", operation)
            if (game != null) it.put("game", game)
        }

    fun previewSetup(context: Context, bundle: String): JSONObject =
        request(context, "previewSetup", setupBundle = bundle)

    fun importSetup(context: Context, bundle: String, requireVerified: Boolean = false): JSONObject =
        request(context, "importSetup", setupBundle = bundle, requireVerified = requireVerified)

    fun importUpdate(context: Context, bundle: String): JSONObject =
        request(context, "importUpdate", setupBundle = bundle, requireVerified = true)

    fun rollbackUpdate(context: Context) {
        check(request(context, "rollbackUpdate", requireVerified = true).getBoolean("restored"))
    }

    fun select(context: Context, slot: String, id: String) {
        request(context, "select", id) { it.put("slot", slot) }
    }

    /** Caller holds the runtime data lease on the serialized component worker. */
    internal fun stageAndPromote(context: Context, id: String, proof: JSONObject, kit: JSONObject, stage: Boolean) {
        check(DevComponentConfig.adbAutomation && OfflineComponent.isBundled(kit.getString("sources")))
        val base = storedConfiguration(context)
        check(base.optString("catalog") == kit.getString("catalog") || OfflineDriverUpdate.source(context, base, id) != null)
        // The development selection may be pinned. It must agree with the real GPU,
        // and the native promotion request never receives an override.
        val hardware = request(context, "status", offlineKit = kit, requireVerified = true, hardwareTier = true)
        check(!hardware.getBoolean("devTier") && hardware.getString("tier") == proof.getString("tier"))
        if (stage) downloadAndInstall(context, id, { _, _ -> })
        // Only promote once the exact installed build is visible in the launch catalog.
        val items = JSONObject(checkNotNull(catalog(context))).getJSONArray("components")
        check((0 until items.length()).any { i ->
            val item = items.getJSONObject(i)
            item.getString("id") == id && item.getString("sha256") == proof.getString("sha256")
        })
        val reply = request(context, "promoteOfflineDriver", id, requireVerified = true, offlineKit = kit, hardwareTier = true) {
            it.put("config", proof)
        }
        check(reply.getString("selected") == id && reply.getString("sha256") == proof.getString("sha256"))
    }

    /** Hold [id] at its installed build: installs of another build are refused until released. */
    fun hold(context: Context, id: String) { request(context, "hold", id) }

    fun unhold(context: Context, id: String) { request(context, "unhold", id) }

    /** Bytes per area: payloads, trees, downloads, prefixes, total. */
    fun usage(context: Context): JSONObject = request(context, "usage")

    /** Ops whose desktop rootfs space check needs the free bytes. */
    private val SPACE_OPS = setOf("offset", "install", "prepare")

    fun desktopStatus(context: Context, kit: OfflineDesktop?): JSONObject = request(context, "status", desktop = kit)

    /** Starts the desktop rootfs pre-unpack (`prepare`); the reply has the [desktopPrepareStatus] shape. */
    fun desktopPrepare(context: Context, kit: OfflineDesktop?): JSONObject = request(context, "prepare", desktop = kit)

    /** `state` = idle / running / done / cancelled / failed / notInstalled, plus `percent`, `code`, `detail`. */
    fun desktopPrepareStatus(context: Context, kit: OfflineDesktop?): JSONObject = request(context, "prepareStatus", desktop = kit)

    /** Pauses a running pre-unpack; its partial tree stays and the next [desktopPrepare] resumes it. */
    fun desktopPrepareCancel(context: Context, kit: OfflineDesktop?): Boolean =
        request(context, "prepareCancel", desktop = kit).optBoolean("cancelled")

    /** Drops every breakpoint of the desktop install (part files, paused unpack); an installed payload stays. */
    fun desktopDiscard(context: Context): JSONObject = request(context, "desktopDiscard", desktop = desktopKit(context))

    /** Remove unreferenced payloads/trees; returns freed bytes. Refused while a session runs. */
    fun collectGarbage(context: Context): Long = request(context, "gc").getLong("freed")

    /** Delete the Wine prefix of [profile] (or [game]'s own prefix). Refused while a session runs. */
    fun resetPrefix(context: Context, profile: String, game: String? = null): Boolean =
        RuntimeDataLease.acquire(context.filesDir).use {
            request(context, "resetPrefix") { json ->
                json.put("profile", profile)
                if (game != null) json.put("game", game)
            }.getBoolean("reset")
        }

    /**
     * 「重新获取 Steam 客户端」 plan (Rust `maintenance::steam_refetch`), changes nothing: `scope`,
     * `updaterPresent`, `remove` [{path, kind, bytes}], `removeBytes`, `keep` [{path, reason}].
     * [scope] `package` (default: downloads + install record) or `client` (also the client trees).
     */
    fun steamRefetchPlan(context: Context, steamDir: File, scope: String = "package"): JSONObject =
        request(context, "steamRefetchPlan") { it.put("steamDir", steamDir.absolutePath).put("scope", scope) }

    /**
     * Deletes what the plan lists (rebuilt natively, never taken from here): `{scope, removed, freed}`.
     * Games, logins and user data stay; refused while a session runs. Component thread.
     */
    fun steamRefetch(context: Context, steamDir: File, scope: String = "package"): JSONObject =
        request(context, "steamRefetch") { it.put("steamDir", steamDir.absolutePath).put("scope", scope) }

    /** `{custom, config}` of [game] in session type [profile]. */
    fun gameConfig(context: Context, profile: String, game: String, windowsLaunch: Boolean = false,
                   installDir: String? = null, steamDir: String? = null): JSONObject =
        request(context, "gameConfig") { json ->
            json.put("profile", profile).put("game", game)
            if (windowsLaunch) {
                json.put("windowsLaunch", true)
                putInstall(context, json, game, installDir, steamDir)
            }
        }

    fun forgetDirectHistory(context: Context, profile: String, game: String) {
        request(context, "forgetDirectHistory") { it.put("profile", profile).put("game", game) }
    }

    private fun putInstall(context: Context, json: JSONObject, game: String?, installDir: String?, steamDir: String?) {
        when {
            !installDir.isNullOrBlank() -> json.put("installDir", installDir)
            !steamDir.isNullOrBlank() -> json.put("steamDirs", JSONArray(listOf(steamDir)))
            game != null && GameSettingsScope.isSteamAppId(game) -> {
                val roots = TitleLibraryLocations.steam(context.filesDir, context.getExternalFilesDir(null))
                json.put("steamDirs", JSONArray(roots.map { it.absolutePath }))
            }
        }
    }

    fun setGameConfig(context: Context, profile: String, game: String, config: JSONObject) {
        request(context, "setGameConfig") { it.put("profile", profile).put("game", game).put("config", config) }
    }

    fun restoreGameTrial(context: Context, profile: String, game: String, trial: JSONObject) {
        request(context, "restoreGameTrial") { it.put("profile", profile).put("game", game).put("config", trial) }
    }

    fun removeGameConfig(context: Context, profile: String, game: String) {
        request(context, "removeGameConfig") { it.put("profile", profile).put("game", game) }
    }

    /** Reset tuning without redirecting an existing game's saves to a shared Wine prefix. */
    fun resetGameConfig(context: Context, profile: String, game: String) {
        val config = gameConfig(context, profile, game).getJSONObject("config")
        if (config.optBoolean("separatePrefix")) {
            setGameConfig(context, profile, game, JSONObject().put("separatePrefix", true))
        } else {
            removeGameConfig(context, profile, game)
        }
    }

    /** Smart engine + GPU tier configuration recommendation (Rust `suggestGameConfig`). */
    fun suggestGameConfig(context: Context, game: String?, installDir: String? = null, steamDir: String? = null): JSONObject =
        request(context, "suggestGameConfig") { json ->
            if (!game.isNullOrBlank()) json.put("game", game)
            putInstall(context, json, game, installDir, steamDir)
        }

    /** Per-game persistent cache sizes in bytes (`dxvkBytes`, `vkd3dBytes`, `fexBytes`, `mesaBytes`, `gameBytes`). */
    fun gameCacheStats(context: Context, game: String): JSONObject =
        request(context, "gameCacheStats") { it.put("game", game) }

    /** Clear per-game DXVK / VKD3D / FEX caches (`{freed}`); refused while a session runs. */
    fun clearGameCache(context: Context, game: String): JSONObject =
        request(context, "clearGameCache") { it.put("game", game) }

    private fun call(json: JSONObject): JSONObject = try {
        JSONObject(ComponentNative.call(json.toString()))
    } catch (e: IllegalStateException) {
        throw BridgeError.typed(e)
    }

    // Reading a library never needs the driver catalog, download sources or signing keys.
    private fun libraryRequest(context: Context, op: String): JSONObject =
        JSONObject().put("root", root(context).absolutePath).put("op", op)

    private fun steamSetupState(context: Context, dir: File, game: String, scope: String): JSONObject =
        call(libraryRequest(context, "steamProton").put("scope", scope)
            .put("steamDir", dir.absolutePath).put("game", game))

    fun hasPendingSteamSetup(context: Context, dir: File, game: String): Boolean =
        steamSetupState(context, dir, game, "pending").getBoolean("pending")

    fun canResumeSteam(context: Context, dir: File, game: String): Boolean =
        steamSetupState(context, dir, game, "resume").getBoolean("ready")

    fun steamLibrary(context: Context, dir: File, transfersOnly: Boolean = false): SteamClientSnapshot {
        val op = if (transfersOnly) "steamTransfers" else "library"
        val data = call(libraryRequest(context, op).put("steamDir", dir.absolutePath))
        return SteamClientSnapshot.from(dir, data)
    }

    fun steamBuild(context: Context, dir: File, game: String): Long? =
        call(libraryRequest(context, "steamBuild").put("steamDir", dir.absolutePath).put("game", game))
            .optString("build").toLongOrNull()?.takeIf { it >= 0 }

    /** A read-only probe for the game details page. The session resolves the executable again at launch. */
    fun steamDirectInfo(context: Context, steamDir: String, appId: String): JSONObject =
        call(libraryRequest(context, "steamDirectInfo").put("steamDir", steamDir).put("game", appId))

    /** Re-read the selected .item and check the installation before using Epic protocol activation. */
    fun epicActivation(context: Context, title: DirectTitle): String? {
        require(title.source == TitleSource.Epic)
        val result = request(context, "epicClientInfo", title.id) { it.put("epicDir", title.libraryDir.absolutePath) }
        return if (result.isNull("activation")) null else result.getString("activation")
    }

    /**
     * Non-Steam titles of [source] in [libraryDir] (Rust `localLibrary` / `epicLibrary`):
     * `{games: [{source, id, title, installDir, exe, machine, launchable, error, detail}], invalid: […]}`.
     * `error` is the `launch_error` code a direct launch ([DirectTitle]) is refused with now.
     */
    fun titleLibrary(context: Context, source: TitleSource, libraryDir: File): JSONObject = when (source) {
        TitleSource.Local -> call(libraryRequest(context, "localLibrary").put("gamesDir", libraryDir.absolutePath))
        TitleSource.Epic -> call(libraryRequest(context, "epicLibrary").put("epicDir", libraryDir.absolutePath))
        TitleSource.Gog -> call(libraryRequest(context, "gogLibrary").put("gogDir", libraryDir.absolutePath))
    }

    fun setLocalExe(context: Context, title: DirectTitle, relative: String) {
        require(title.source == TitleSource.Local)
        call(libraryRequest(context, "setLocalExe")
            .put("gamesDir", title.libraryDir.absolutePath).put("id", title.id).put("exe", relative))
    }

    /** Remember that [game] was launched now (orders the library). */
    fun recordLaunch(context: Context, game: String) {
        request(context, "recordLaunch") { it.put("game", game).put("atMs", System.currentTimeMillis()) }
    }

    /**
     * `{game, source, profile, controls, remapCodes}`: [game]'s pad profile, else the default, else
     * built-in. Each control: `{id, kind: button|stick|menu, x, y, size}` plus `bind`, `label`,
     * `keyCode` (buttons), `axisX`/`axisY` (sticks) and `group: "dpad"` for the four D-pad keys.
     */
    fun inputProfile(context: Context, game: String?): JSONObject =
        request(context, "inputProfile") { json -> if (game != null) json.put("game", game) }

    fun setInputProfile(context: Context, game: String?, profile: JSONObject) {
        request(context, "setInputProfile") { json ->
            json.put("config", profile)
            if (game != null) json.put("game", game)
        }
    }

    fun removeInputProfile(context: Context, game: String?) {
        request(context, "removeInputProfile") { json -> if (game != null) json.put("game", game) }
    }

    /**
     * Write the player's pad layout back into [game]'s profile (the default profile when null):
     * [placements] by control id, centre `x`/`y` as fractions of the view, `size` the diameter
     * as a fraction of its short side (0.04..0.45); [opacity] 0..1 or null to keep. All or
     * nothing: an unknown id or an out-of-range value fails and writes nothing. Returns the
     * same shape as [inputProfile].
     */
    fun setInputLayout(context: Context, game: String?, placements: Map<String, PadPlacement>, opacity: Double?): JSONObject =
        request(context, "setInputLayout") { json ->
            val places = JSONObject()
            for ((id, p) in placements) {
                places.put(id, JSONObject().put("x", p.x.toDouble()).put("y", p.y.toDouble()).put("size", p.size.toDouble()))
            }
            val layout = JSONObject().put("placements", places)
            if (opacity != null) layout.put("opacity", opacity)
            json.put("layout", layout)
            if (game != null) json.put("game", game)
        }

    /** Put [game]'s controls back where the default (or built-in) profile has them; same reply as [inputProfile]. */
    fun resetInputLayout(context: Context, game: String?): JSONObject =
        request(context, "resetInputLayout") { json -> if (game != null) json.put("game", game) }

    /**
     * One performance-overlay step: `{sample, reading}`; pass the previous `sample` back as
     * [prev]. [status] is the session status line (frame counter). Also attaches Android SDK
     * battery temperature (SELinux-safe on Android 14+) and optional cached ADPF thermal signals.
     */
    fun perfSample(
        context: Context,
        prev: JSONObject?,
        status: String?,
        thermalHeadroom: Float? = null,
        thermalStatus: Int? = null,
        batteryTempC: Double? = null,
    ): JSONObject {
        return request(context, "perfSample") { json ->
            json.put("atMs", SystemClock.elapsedRealtime()).put("cpus", Runtime.getRuntime().availableProcessors())
            if (prev != null) json.put("prev", prev)
            if (status != null) json.put("statusLine", status)
            if (batteryTempC != null) json.put("batteryTempC", batteryTempC)
            if (thermalHeadroom != null && thermalHeadroom.isFinite() && thermalHeadroom >= 0f) {
                json.put("thermalHeadroom", thermalHeadroom.toDouble())
            }
            if (thermalStatus != null && thermalStatus in 0..6) {
                json.put("thermalStatus", thermalStatus)
            }
        }
    }

    /**
     * Download (resuming any partial file) and transactionally install [id]. [progress] gets
     * (bytes, total). An interrupted transfer keeps its part file for the next attempt.
     *
     * Connection failures are retried a bounded number of times ([DownloadRetry]), each time
     * from the bytes already on disk and, when `sources.json` lists mirrors, from the next
     * source; [retrying] is told before each wait. The caller owns [cancelled] from the moment
     * the job is queued through its last volume. Once the store starts committing, it finishes.
     */
    fun downloadAndInstall(
        context: Context,
        id: String,
        progress: (Long, Long) -> Unit,
        installing: () -> Unit = {},
        retrying: (RetryNotice) -> Unit = {},
        desktop: OfflineDesktop? = null,
        cancelled: () -> Boolean = { false },
    ) {
        if (cancelled()) throw DownloadCancelled()
        request(context, "recover", desktop = desktop)
        var mirrors: ComponentMirrors? = null
        var network: Long? = null
        while (true) {
            if (cancelled()) throw DownloadCancelled()
            val plan = request(context, "offset", id, desktop = desktop)
            // An APK read never enters the network retry or mirror-selection loop.
            if (plan.has("offlineSha256")) {
                OfflineComponent.transfer(
                    plan.get("offlineSha256") as? String ?: error(uiText(R.string.setup_missing_sha)),
                    File(plan.getString("part")), plan.getLong("offset"), plan.getLong("size"),
                    open = { context.assets.open(it) }, cancelled = cancelled, progress = progress,
                )
                break
            }
            val primary = plan.optJSONArray("urls")?.let { array -> List(array.length()) { array.getString(it) } }
                ?: listOf(plan.getString("url"))
            val verified = plan.optBoolean("verified") && hasProductKeys(context)
            val offset = plan.getLong("offset")
            val total = plan.getLong("size")
            if (offset == total) break
            if (mirrors == null) {
                if (verified && UpdateSources.fromFolder(
                        context, primary, File(plan.getString("part")), offset, total,
                        if (plan.isNull("partSize")) null else plan.getLong("partSize"),
                        cancelled, progress,
                    )) break
                val automatic = verified && UpdateSources.mode(context) == UpdateSources.AUTO
                if (automatic && primary.size > 1) network = UpdateSources.network(context)
                val ordered = if (verified) UpdateSources.order(context, primary, network) else primary
                check(ordered.isNotEmpty()) { uiText(R.string.setup_no_mirrors) }
                mirrors = ComponentMirrors(ordered, automatic)
            }
            try {
                transfer(context, id, plan, mirrors, verified, cancelled, progress)
                if (plan.getLong("volumeStart") + plan.getLong("volumeSize") == total) break
                mirrors.nextVolume()
            } catch (failure: Exception) {
                if (cancelled()) throw DownloadCancelled()
                val notice = mirrors.retry(failure) ?: continue
                retrying(notice)
                waitUnlessCancelled(notice.delayMs, cancelled)
            }
        }
        if (cancelled()) throw DownloadCancelled()
        installing()
        request(context, "install", id, desktop = desktop)
        mirrors?.let { UpdateSources.routes.remember(network, it.urls[it.index], downloaded = true) }
    }

    /** Fetch one volume. Rust derives the URL suffix and validates ranges relative to this volume. */
    private fun transfer(context: Context, id: String, plan: JSONObject, mirrors: ComponentMirrors, verified: Boolean,
                         cancelled: () -> Boolean, progress: (Long, Long) -> Unit) {
        val proxy = proxyOf(plan)
        val urls = mirrors.urls
        val volume = ComponentVolume(plan.getLong("volumeStart"), plan.getLong("volumeSize"),
            plan.getLong("offset"), plan.getLong("size"))
        val connection = ComponentDownload.open(URL(urls[mirrors.index] + plan.getString("suffix")), allowRedirect = {
            ComponentDownload.reviewedOrigin(it, urls) || verified && (
                DefaultSetupSource.allowsCdnRedirect(context, urls, it) || UpdateSources.allowsRedirect(context, urls, it))
        }) { target ->
            if (cancelled()) throw DownloadCancelled()
            val opened = if (proxy != null) target.openConnection(proxy) else target.openConnection()
            (opened as HttpURLConnection).apply {
                connectTimeout = 15_000
                readTimeout = 30_000
                setRequestProperty("Accept-Encoding", "identity")
                volume.range?.let { setRequestProperty("Range", it) }
            }
        }
        try {
            val status = DownloadRetry.networkRead { connection.responseCode }
            mirrors.checkStatus(status)
            val decision = request(context, "decide", id) {
                it.put("status", status).put("requested", volume.offset)
                connection.getHeaderField("Content-Range")?.let { range -> it.put("contentRange", range) }
            }.getString("decision")
            DownloadRetry.networkRead { connection.inputStream }.use { input ->
                val window = if (mirrors.monitorSpeed) DownloadRateWindow() else null
                volume.receive(File(plan.getString("part")), decision, connection.contentLengthLong, input,
                    cancelled, window, progress)
            }
        } finally {
            connection.disconnect()
        }
    }

    /** `sources.json` proxy as validated by Rust, or null for the system network settings. */
    private fun proxyOf(plan: JSONObject): Proxy? {
        val proxy = plan.optJSONObject("proxy") ?: return null
        return Proxy(Proxy.Type.HTTP, InetSocketAddress.createUnresolved(proxy.getString("host"), proxy.getInt("port")))
    }

    private fun waitUnlessCancelled(delayMs: Long, cancelled: () -> Boolean) {
        val until = SystemClock.uptimeMillis() + delayMs
        while (SystemClock.uptimeMillis() < until) {
            if (cancelled()) throw DownloadCancelled()
            Thread.sleep(100)
        }
        if (cancelled()) throw DownloadCancelled()
    }
}
