package com.langame.lunet

import java.util.concurrent.CopyOnWriteArrayList

// Optional online API contract. The shipped client integration uses EpicStore and
// EpicClientAction. A cached account is never treated as a live authenticated API session.

/** Backend failure codes (Rust `EpicErrorKind`), `launch_error` style; [fromCode] maps the wire code. */
internal enum class EpicLauncherFailure(val code: String, val retryable: Boolean) {
    LauncherMissing("epic_launcher_missing", false),
    LauncherExited("epic_launcher_exited", true),
    LauncherPresentUnavailable("epic_launcher_present_unavailable", true),
    NotSignedIn("epic_not_signed_in", false),
    SignInFailed("epic_sign_in_failed", true),
    SignInCancelled("epic_sign_in_cancelled", true),
    TokenStoreUnavailable("epic_token_store_unavailable", false),
    Network("epic_network", true),
    LibrarySyncFailed("epic_library_sync_failed", true),
    InstallFailed("epic_install_failed", true),
    UpdateRequired("epic_update_required", false),
    OfflineUnavailable("epic_offline_unavailable", false),
    CloudSaveConflict("epic_cloud_save_conflict", false),
    /** Shared with the direct-launch listing ([HomeTitles.blockedLabel]). */
    LauncherRequired("launcher_required", false),
    AntiCheat("anti_cheat", false),
    SpaceInsufficient("space_insufficient", false),
    InstallIncomplete("install_incomplete", false);

    companion object {
        fun fromCode(code: String?): EpicLauncherFailure? = entries.firstOrNull { it.code == code }
    }
}

/**
 * State machine of the Epic tab: 未登录 [SignedOut] → 登录中 [SigningIn] → 已登录 [SignedIn] →
 * 库同步 [Syncing] → 可启动 [Ready] ⇄ 安装/更新 [Installing]; any step → [Failed]. [LauncherMissing]
 * (no launcher component; direct starts still work) and [Unsupported] sit before all of them.
 */
internal sealed interface EpicLauncherState {
    object Unsupported : EpicLauncherState
    object LauncherMissing : EpicLauncherState
    object SignedOut : EpicLauncherState
    object SigningIn : EpicLauncherState
    data class SignedIn(val displayName: String? = null) : EpicLauncherState
    object Syncing : EpicLauncherState
    data class Installing(
        val appName: String,
        val percent: Int? = null,
        val doneBytes: Long? = null,
        val totalBytes: Long? = null,
    ) : EpicLauncherState
    data class Ready(val offline: Boolean = false) : EpicLauncherState
    data class Failed(val failure: EpicLauncherFailure, val detail: String? = null) : EpicLauncherState {
        val retryable: Boolean get() = failure.retryable
    }

    companion object {
        /**
         * Parses Rust's `EpicLauncherState` JSON (`{"state": "installing", "appName": …}`), given as a
         * field lookup so no JSON type is needed here. Unknown states and failure codes give null.
         */
        fun fromWire(field: (String) -> String?): EpicLauncherState? = when (field("state")) {
            "unsupported" -> Unsupported
            "launcher_missing" -> LauncherMissing
            "signed_out" -> SignedOut
            "signing_in" -> SigningIn
            "signed_in" -> SignedIn(field("displayName")?.takeIf { it.isNotBlank() })
            "syncing" -> Syncing
            "installing" -> field("appName")?.takeIf { it.isNotBlank() }?.let { app ->
                Installing(app, field("percent")?.toIntOrNull()?.coerceIn(0, 100),
                    field("doneBytes")?.toLongOrNull(), field("totalBytes")?.toLongOrNull())
            }
            "ready" -> Ready(field("offline") == "true")
            "failed" -> EpicLauncherFailure.fromCode(field("error"))?.let { Failed(it, field("detail")?.takeIf { d -> d.isNotBlank() }) }
            else -> null
        }

        /** 「进入 Epic 启动器」 works once a launcher exists, whatever the sign-in state. */
        fun enterable(state: EpicLauncherState): Boolean = state !is Unsupported && state !is LauncherMissing
    }
}

/** How an Epic title starts (Rust `EpicLaunchMode`). */
internal enum class EpicLaunchMode(val id: String) {
    /** `epicDirect` ([DirectTitle]): the exe under the pinned Wine, no launcher. */
    Direct("direct"),
    /** Through the Epic launcher, which passes the exchange code / ownership token. */
    ViaLauncher("via_launcher"),
    /** Cannot start; [EpicCard.error] says why. */
    Blocked("blocked");

    companion object {
        fun fromId(id: String?): EpicLaunchMode? = entries.firstOrNull { it.id == id }
    }
}

/**
 * Card data of one Epic title (home wall, Epic tab, 「全部游戏」). Built on the existing listing
 * row; the catalog fields stay null until the listing reports them (Rust `EpicCard`).
 */
internal data class EpicCard(
    val row: TitleRow,
    val mode: EpicLaunchMode,
    val error: String?,
    val namespace: String? = null,
    val catalogItemId: String? = null,
    val version: String? = null,
    val installSize: Long? = null,
    val requiresAuth: Boolean = false,
) {
    val appName: String get() = row.id
    val title: String get() = row.title
}

internal object EpicCards {
    /**
     * Same rule as Rust `epic::decide`: a startable row is [EpicLaunchMode.Direct]; a
     * `launcher_required` row goes through the launcher only while [launcher] is available;
     * every other refusal stays [EpicLaunchMode.Blocked] with its code.
     */
    fun from(row: TitleRow, launcher: EpicLauncherSupport): EpicCard = when {
        HomeTitles.canLaunch(row) -> EpicCard(row, EpicLaunchMode.Direct, null)
        row.error == EpicLauncherFailure.LauncherRequired.code && launcher.available ->
            EpicCard(row, EpicLaunchMode.ViaLauncher, null)
        else -> EpicCard(row, EpicLaunchMode.Blocked, row.error ?: UNKNOWN)
    }

    /** Cards of the Epic rows of a listing, listing order kept. */
    fun all(rows: List<TitleRow>, launcher: EpicLauncherSupport): List<EpicCard> =
        rows.filter { it.source == TitleSource.Epic }.map { from(it, launcher) }

    /** Refusal without a code (never startable, shown as 「不可用」). */
    const val UNKNOWN = "unknown"
}

/** Which launcher page [EpicLauncher.enter] opens. */
internal enum class EpicLauncherPage { Library, SignIn }

/** Online backend capability, independent of the local library and the Linux desktop. */
internal interface EpicLauncherSupport {
    val available: Boolean
}

internal object NoEpicLauncher : EpicLauncherSupport {
    override val available = false
}

internal interface EpicLauncher : EpicLauncherSupport {
    /** False while no real backend is behind this interface. */
    val connected: Boolean
    override val available: Boolean get() = connected && EpicLauncherState.enterable(state())
    fun state(): EpicLauncherState
    /** 「进入 Epic 启动器」: start the launcher session at [page] (sign-in, store and installs happen there). */
    fun enter(page: EpicLauncherPage = EpicLauncherPage.Library)
    fun signOut()
    /** Re-list the library (after an install, or from 「重新扫描」). */
    fun syncLibrary()
    fun install(appName: String)
    fun cancelInstall(appName: String)
    /** Starts a [EpicLaunchMode.ViaLauncher] card; Direct cards keep the existing [DirectTitle] path. */
    fun launchViaLauncher(card: EpicCard)
    /** Called with every state change on the posting thread (main); close to stop. */
    fun observe(listener: (EpicLauncherState) -> Unit): AutoCloseable
}

/** Route-dependent half: starts and watches the launcher. Filled in once the route is decided. */
internal interface EpicBackend {
    /** The launcher component is installed and its readiness profile is ready. */
    val installed: Boolean
    fun enter(page: EpicLauncherPage)
    fun signOut()
    fun sync()
    fun install(appName: String)
    fun cancelInstall(appName: String)
    fun launch(card: EpicCard)
}

/** No launcher yet: nothing is installed and every request is ignored. */
internal object PendingEpicBackend : EpicBackend {
    override val installed = false
    override fun enter(page: EpicLauncherPage) = Unit
    override fun signOut() = Unit
    override fun sync() = Unit
    override fun install(appName: String) = Unit
    override fun cancelInstall(appName: String) = Unit
    override fun launch(card: EpicCard) = Unit
}

/**
 * [EpicLauncher] over an [EpicBackend]: keeps the current state, which the backend's observer
 * feeds through [update], and notifies listeners through [post] (the main-thread handler in the
 * app, inline in tests). Requests the current state does not allow are ignored.
 */
internal class GuestEpicLauncher(
    private val backend: EpicBackend,
    private val post: (Runnable) -> Unit,
) : EpicLauncher {
    @Volatile
    private var current: EpicLauncherState =
        if (backend.installed) EpicLauncherState.SignedOut else EpicLauncherState.LauncherMissing
    private val listeners = CopyOnWriteArrayList<(EpicLauncherState) -> Unit>()

    override val connected: Boolean get() = backend.installed

    override fun state(): EpicLauncherState = current

    /** A new state from the backend's observer; repeats are dropped. */
    fun update(state: EpicLauncherState) {
        if (state == current) return
        current = state
        post(Runnable { listeners.forEach { it(state) } })
    }

    override fun enter(page: EpicLauncherPage) {
        if (available) backend.enter(page)
    }

    override fun signOut() {
        if (connected) backend.signOut()
    }

    override fun syncLibrary() {
        val s = current
        if (s is EpicLauncherState.SignedIn || s is EpicLauncherState.Ready) backend.sync()
    }

    override fun install(appName: String) {
        if (current is EpicLauncherState.Ready && appName.isNotBlank()) backend.install(appName)
    }

    override fun cancelInstall(appName: String) {
        val s = current
        if (s is EpicLauncherState.Installing && s.appName == appName) backend.cancelInstall(appName)
    }

    override fun launchViaLauncher(card: EpicCard) {
        if (card.mode == EpicLaunchMode.ViaLauncher && available) backend.launch(card)
    }

    override fun observe(listener: (EpicLauncherState) -> Unit): AutoCloseable {
        listeners += listener
        return AutoCloseable { listeners -= listener }
    }
}
