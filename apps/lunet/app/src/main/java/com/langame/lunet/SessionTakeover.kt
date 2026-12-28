package com.langame.lunet

import android.animation.ValueAnimator
import android.app.Activity
import android.graphics.Bitmap
import android.graphics.Typeface
import android.graphics.Outline
import android.graphics.RenderEffect
import android.graphics.Shader
import android.graphics.drawable.GradientDrawable
import android.os.Build
import android.text.SpannableStringBuilder
import android.text.Spanned
import android.text.TextUtils
import android.text.style.ForegroundColorSpan
import android.text.style.RelativeSizeSpan
import android.text.style.StyleSpan
import android.view.Gravity
import android.view.ViewOutlineProvider
import android.view.View
import android.view.ViewGroup
import android.widget.Button
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.ScrollView
import android.widget.TextView

/** Coarse phase of a session start, as the takeover layer shows it. */
internal enum class TakeoverStep { Preparing, Components, Launching, Ready }

/** What a re-attached session's layer does on one status line; see [SessionTakeoverPolicy.reattachGate]. */
internal enum class ReattachGate { Steps, Cover, Ready }

internal data class TakeoverState(
    val step: TakeoverStep,
    val label: String,
    val percent: Int?,
    val handOver: Boolean,
    val canShowSteam: Boolean = false,
)

/**
 * One end request per [LinuxSessionActivity]. The quiet desktop exit (polled every
 * [LinuxSessionActivity] tick), the menu's 「结束会话」 / 「退出桌面」, the panel's 「取消」 /
 * 「返回」 and the finishing Activity all go through [request]; only the first one stops the
 * session, and once it is set the poll stops reading the (now final) status.
 */
internal class SessionEndGuard {
    @Volatile var requested = false
        private set

    /** True for the first call only: that caller ends the session. */
    @Synchronized
    fun request(): Boolean {
        if (requested) return false
        requested = true
        return true
    }
}

/**
 * Decides when the takeover layer of [LinuxSessionActivity] gives the screen to the guest.
 *
 * The gate is the native `first_present=1` token ([GuestLaunchStatus.firstPresent]): the first
 * guest buffer reached the Surface. That is the first client picture, not necessarily the game's
 * first 3D frame. Big Picture can present Xwayland's background before the client starts;
 * [SteamStartup] supplies progress while the updater or auto-login is busy. A status line without the token
 * (older native build) is not ready: the layer stays up with the real step and Cancel, and the
 * old frame counters are not read. Before that every step comes from the real status (component
 * pinning, unpacking, Wine prefix, rootfs import, compositor start); nothing is timed or
 * invented. Once handed over the state never goes back, except on a re-attach ([resumeExisting]).
 *
 * The launching step says so after [SLOW_LAUNCH_MS] without a first present; the native
 * first-frame budget still ends it with `launch_error=no_first_present`.
 */
internal class SessionTakeoverPolicy(
    private val launchingLabel: String,
    private val clock: () -> Long = { System.nanoTime() / 1_000_000 },
    /**
     * Steam: hand over only on a full-screen picture. Native sends `usable_present=0|1`
     * ([GuestLaunchStatus.usablePresent]; 1 once a present passes the k50 watchdog's size test):
     * `usable_present=0` keeps the layer up even with `first_present=1` (small Steam windows);
     * without the token it hands over as before.
     */
    val waitsForUsablePresent: Boolean = false,
) {
    var handedOver = false
        private set
    private var resumed = false
    private var resumedAt: Long? = null
    private var launchingSince: Long? = null

    /**
     * A live session was re-attached to a (new) Surface. See [reattachGate]: a session that never
     * presented keeps the normal steps; with today's native (no per-Surface token) a presented
     * session hands over at once, as before.
     */
    fun resumeExisting() {
        resumed = true
        resumedAt = null
    }

    fun observe(status: String?, steam: SteamStartup.Progress? = null): TakeoverState {
        // A session-ending failure wins over every hand-over: the layer covers the guest again.
        sessionError(status)?.let { error ->
            resumed = false
            handedOver = false
            return TakeoverState(TakeoverStep.Launching, error.message, null, false)
        }
        if (steam != null && waitsForUsablePresent && !handedOver && status != null && firstFrameReady(status)) {
            return TakeoverState(TakeoverStep.Launching, steam.phase.label, steam.percent, false,
                canShowSteam = usable(status))
        }
        if (resumed) {
            val now = clock()
            val since = resumedAt ?: now.also { resumedAt = it }
            when (reattachGate(status, now - since)) {
                ReattachGate.Ready -> {
                    resumed = false
                    handedOver = true
                    return READY
                }
                ReattachGate.Cover -> {
                    handedOver = false
                    return RECONNECTING
                }
                // Never presented: fall through to the normal steps (first_present=1 hands over).
                ReattachGate.Steps -> {
                    resumed = false
                    handedOver = false
                }
            }
        }
        if (handedOver || (status != null && firstFrameReady(status) && usable(status))) {
            handedOver = true
            return READY
        }
        if (status == null || status == NOT_STARTED) {
            return TakeoverState(TakeoverStep.Preparing, HomeUiText.takeoverPreparing, null, false)
        }
        preparation(status)?.let { return it }
        // `starting compositor` and anything after it until the first present: the guest program
        // (Steam, the game, vkcube, …) is starting behind the layer.
        val now = clock()
        val since = launchingSince ?: now.also { launchingSince = it }
        return TakeoverState(TakeoverStep.Launching, launchingLabel(launchingLabel, now - since), null, false)
    }

    // `usable_present=0` keeps the cover (Steam only); missing token = the old path (hand over on
    // first_present=1). Once handed over the layer never comes back for it ([handedOver] is sticky).
    private fun usable(status: String): Boolean = !waitsForUsablePresent || GuestLaunchStatus.usablePresent(status) != false

    companion object {
        /** Launching this long without a first present: the step says it is slow and can be cancelled. */
        const val SLOW_LAUNCH_MS = 20_000L

        /** Still launching after this long: a second line says a first start can take minutes. */
        const val VERY_SLOW_LAUNCH_MS = 60_000L

        /** A re-attach covers at most this long waiting for a present on the new Surface, then shows it. */
        const val REATTACH_COVER_MAX_MS = 3_000L

        private val READY get() = TakeoverState(TakeoverStep.Ready, HomeUiText.takeoverReady, null, true)

        /** Layer shown over a re-attached live session until its picture is back on the new Surface. */
        val RECONNECTING get() = TakeoverState(TakeoverStep.Launching, HomeUiText.takeoverReconnecting, null, false)

        fun d3d11LaunchingLabel(title: DirectTitle?): String = when {
            title == null -> HomeUiText.takeoverDisplay
            title.epicTicket?.startsWith(EpicClientAction.INSTALL_TICKET) == true -> HomeUiText.takeoverEpicInstaller
            !title.isGame -> HomeUiText.takeoverEpicClient
            else -> HomeUiText.takeoverDirect
        }

        fun launchingLabel(label: String, launchingMs: Long): String = when {
            label == HomeUiText.takeoverEpicInstaller && launchingMs >= VERY_SLOW_LAUNCH_MS ->
                uiText(R.string.session_epic_cancel, label)
            launchingMs >= VERY_SLOW_LAUNCH_MS -> label + "\n" + HomeUiText.takeoverVerySlow
            launchingMs >= SLOW_LAUNCH_MS -> label + "\n" + HomeUiText.takeoverSlow
            else -> label
        }

        /**
         * What the poll reads. [LinuxSessionService.lastStatus] keeps the final line after the
         * service let the handle go, so a watchdog end or a Steam crash is still shown; nothing once
         * this Activity asked for the end itself ([SessionEndGuard]).
         */
        fun pollStatus(endRequested: Boolean, lastStatus: () -> String?): String? =
            if (endRequested) null else lastStatus()

        /**
         * One status line after [SessionTakeoverPolicy.resumeExisting], [elapsedMs] since it:
         * - explicit `first_present=0`: the session never showed a picture; normal [ReattachGate.Steps];
         * - per-Surface tokens `surface_generation=<n> surface_present=<m> content_present=0|1`
         *   (native `android_last_present::surface_tokens`): [ReattachGate.Cover] until `m >= n` and
         *   `content_present` is not 0 (the new Surface showed a non-black guest frame), or
         *   [REATTACH_COVER_MAX_MS], then [ReattachGate.Ready]. Without `content_present` (older
         *   native) `m >= n` alone decides;
         * - otherwise (today's native: `first_present=1` is per session, nothing per Surface):
         *   [ReattachGate.Ready] at once, the previous behaviour. No status yet: cover up to the max.
         */
        fun reattachGate(status: String?, elapsedMs: Long): ReattachGate {
            if (status == null) return if (elapsedMs >= REATTACH_COVER_MAX_MS) ReattachGate.Ready else ReattachGate.Cover
            if (token(status, "first_present") == "0") return ReattachGate.Steps
            val generation = token(status, "surface_generation")?.toLongOrNull()
            val shown = token(status, "surface_present")?.toLongOrNull()
            if (generation == null || shown == null) return ReattachGate.Ready
            // `content_present=0`: the new Surface showed only black so far; keep covering.
            val content = token(status, "content_present") != "0"
            val back = shown >= generation && content
            return if (back || elapsedMs >= REATTACH_COVER_MAX_MS) ReattachGate.Ready else ReattachGate.Cover
        }

        private fun token(status: String, key: String): String? =
            Regex("""(?:^|\s)${Regex.escape(key)}=(\S+)""").find(status)?.groupValues?.get(1)

        /** [LinuxSessionService.status] without a live handle. */
        private val PROGRESS_PERCENT = Regex("""(\d{1,3})%\s*$""")

        /** Shared by the launch screen and the progress-only guest diagnostics. */
        fun preparation(status: String): TakeoverState? {
            val label = when {
                "pinning components" in status -> HomeUiText.takeoverPinning
                "unpacking " in status -> HomeUiText.takeoverUnpacking
                "preparing Wine prefix" in status -> HomeUiText.takeoverWinePrefix
                "importing rootfs" in status -> HomeUiText.takeoverRootfs
                else -> return null
            }
            val percent = PROGRESS_PERCENT.find(status)?.groupValues?.get(1)?.toInt()?.coerceAtMost(100)
            return TakeoverState(TakeoverStep.Components, label, percent, false)
        }

        const val NOT_STARTED = "未启动"

        fun sessionError(status: String?): TakeoverError? = TakeoverError.specific(GuestLaunchStatus.failure(status))

        /** First client picture on the Surface (`first_present=1`); false when the token is absent. */
        fun firstFrameReady(status: String): Boolean = GuestLaunchStatus.firstPresent(status)

        /**
         * Offer 「在 Steam 中启动」 on a failure: only for a direct launch whose classified failure
         * carries `launch_suggest=steam_client`. Never on the Steam client path.
         */
        fun suggestSteamClient(direct: Boolean, failure: GuestLaunchStatus.Failure?): Boolean =
            direct && failure?.suggestSteamClient == true

        /** Launch label of a Steam session: client only, client opening a game, or direct game start. */
        fun steamLaunchingLabel(game: String?, direct: Boolean): String = when {
            // No game: the Steam client opens in Big Picture (Steam tab 「进入 Steam 大屏」).
            game.isNullOrBlank() -> HomeUiText.takeoverSteamBigPicture
            direct -> HomeUiText.takeoverDirect
            else -> HomeUiText.takeoverGame
        }
    }
}

/** How the takeover layer's right side is dressed; see [TakeoverArt.mode]. */
internal enum class TakeoverArtMode {
    /** Wide Steam hero: shown full-bleed, clear on the right, faded under the text column. */
    Backdrop,
    /** Tall Steam cover only: a cover card on the right over a darkened copy of itself. */
    Poster,
    /** No art (Local / Epic, or no cover yet): plain gradient with the home tiles' initial block. */
    Monogram,
    /** No art and no usable initial (desktop session): the plain gradient alone. */
    Plain,
}

/** Pure rules for the takeover layer's art; no Android types so they stay unit-testable. */
internal object TakeoverArt {
    /** Same-key cached art may survive a retry, but must never paint an ended host or other game.
     * Fallback callers separately retain their request-generation check and existing key trimming.
     */
    fun canApplyResult(loadedAppId: String, currentAppId: String?, hostFinishing: Boolean, hostDestroyed: Boolean): Boolean =
        !hostFinishing && !hostDestroyed && loadedAppId == currentAppId

    /** Steam app ids are decimal; anything else (none for Local / Epic) gets no cover lookup. */
    fun steamAppId(game: String?): String? =
        game?.trim()?.takeIf { it.isNotEmpty() && it.length <= 12 && it.all { c -> c in '0'..'9' } }

    /** Initial for the art-less block, like the home tiles; none for the Steam desktop or KDE Plasma title. */
    fun monogram(title: String?): String? =
        title?.takeIf { it.isNotBlank() && it != HomeUiText.desktopTitle && it != HomeUiText.linuxTitle }?.let(HomeTitles::monogram)

    fun mode(artWidth: Int, artHeight: Int, title: String?): TakeoverArtMode = when {
        artWidth > 0 && artHeight > 0 -> if (artWidth >= artHeight) TakeoverArtMode.Backdrop else TakeoverArtMode.Poster
        monogram(title) != null -> TakeoverArtMode.Monogram
        else -> TakeoverArtMode.Plain
    }

    /** Backdrop opacity per mode: the hero is the right-side picture, the poster copy only a tint. */
    fun backdropAlpha(mode: TakeoverArtMode): Float = when (mode) {
        TakeoverArtMode.Backdrop -> 0.82f
        TakeoverArtMode.Poster -> 0.28f
        TakeoverArtMode.Monogram, TakeoverArtMode.Plain -> 0.42f
    }
}

/** Keep the Surface rendering while only the foreground layer can receive focus. */
internal fun ViewGroup.setSessionCovered(covered: Boolean) {
    importantForAccessibility = if (covered) View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
        else View.IMPORTANT_FOR_ACCESSIBILITY_AUTO
    descendantFocusability = if (covered) ViewGroup.FOCUS_BLOCK_DESCENDANTS else ViewGroup.FOCUS_BEFORE_DESCENDANTS
    if (covered && hasFocus()) clearFocus()
}

/** Keep recovery actions reachable even with large text and a long explanation. */
internal fun Activity.sessionActions(vararg controls: View) = HorizontalScrollView(this).apply {
    isHorizontalScrollBarEnabled = false
    val row = LinearLayout(context).apply { gravity = Gravity.CENTER_VERTICAL }
    val side = dp(LunetStyle.TOOL_DP)
    for (control in controls) {
        row.addView(control, LinearLayout.LayoutParams(if (control is Button) -2 else side, side).apply {
            if (control is Button) marginEnd = row.dp(6)
        })
    }
    addView(row, FrameLayout.LayoutParams(-2, -2))
}

/** Status can scroll independently of the actions. */
internal class SessionTakeoverView(
    activity: Activity,
    private val gameLayer: ViewGroup,
    private val onCoverChanged: (Boolean) -> Unit,
) : FrameLayout(activity) {
    private val host = activity
    private val art = ImageView(activity).apply {
        scaleType = ImageView.ScaleType.CENTER_CROP
        alpha = TakeoverArt.backdropAlpha(TakeoverArtMode.Plain)
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
    }
    private val scrim = View(activity)
    /** Right-side card: the tall cover, or the home tiles' initial block when there is no art. */
    private val poster = FrameLayout(activity).apply {
        visibility = GONE
        elevation = dp(14).toFloat()
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
        outlineProvider = object : ViewOutlineProvider() {
            override fun getOutline(view: View, outline: Outline) {
                outline.setRoundRect(0, 0, view.width, view.height, view.dp(16).toFloat())
            }
        }
        clipToOutline = true
    }
    private val posterImage = ImageView(activity).apply {
        scaleType = ImageView.ScaleType.CENTER_CROP
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
    }
    private val posterLetter = LunetStyle.text(activity, "", 64f).apply {
        typeface = Typeface.create(Typeface.DEFAULT, 720, false)
        gravity = Gravity.CENTER
        maxLines = 1
        setAutoSizeTextTypeUniformWithConfiguration(18, 76, 2, android.util.TypedValue.COMPLEX_UNIT_DIP)
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
        setPadding(dp(12), 0, dp(12), 0)
    }
    /** Bumped on every [setArt]; a late cover lookup for an older call is dropped. */
    private var artGeneration = 0
    /** Keep the session type separate from the product name. */
    private val kicker = LunetStyle.text(activity, "", 14f, LunetStyle.secondary).apply {
        visibility = GONE
    }
    private val title = homeHeading(activity, HomeUiText.desktopTitle, 36f).apply {
        maxLines = 2
        ellipsize = TextUtils.TruncateAt.END
    }
    val label: TextView = LunetStyle.text(activity, HomeUiText.takeoverPreparing, 16f, LunetStyle.secondary).apply {
        accessibilityLiveRegion = ACCESSIBILITY_LIVE_REGION_POLITE
        setLineSpacing(dp(if (resources.configuration.screenHeightDp < 400) 2 else 4).toFloat(), 1f)
        fontFeatureSettings = "tnum"
    }
    val bar = ProgressBar(activity, null, android.R.attr.progressBarStyleHorizontal).apply {
        max = 100
        isIndeterminate = true
        progressDrawable = LunetStyle.progressDrawable(activity, trackColor = LunetStyle.border)
        indeterminateTintList = android.content.res.ColorStateList.valueOf(LunetStyle.accent)
    }
    val cancel = LunetStyle.icon(activity, R.drawable.ic_close, HomeUiText.takeoverCancel) {}
    val showSteam = LunetStyle.pageAction(activity, R.drawable.ic_display, HomeUiText.takeoverSteamShow) {}.apply {
        visibility = GONE
    }
    val alternate = LunetStyle.pageAction(activity, R.drawable.ic_play, HomeUiText.openInSteam) {}.apply {
        tag = "takeover-open-in-steam"
        visibility = GONE
    }
    val secondary: Button = LunetStyle.styleButton(Button(activity)).apply {
        isFocusableInTouchMode = LunetStyle.gamepadNavigation
        visibility = GONE
    }
    val report = LunetStyle.icon(activity, R.drawable.ic_report, SessionMenuText.reportProblem) {
        DiagnosticScreen(host).exportNow()
    }
    private val details = LunetStyle.icon(activity, R.drawable.ic_info, uiText(R.string.session_details)) {}.apply {
        tag = "takeover-details"
        visibility = GONE
    }

    var handedOver = false
        private set
    /** Copy column; slides up into place when the layer first appears ([playEntrance]). */
    private val column = LinearLayout(activity).apply {
        orientation = LinearLayout.VERTICAL
        gravity = Gravity.CENTER_VERTICAL
        setPadding(0, dp(12), 0, dp(12))
    }
    private val scroll = ScrollView(activity).apply { isFillViewport = true }
    private val foregroundPane = LinearLayout(activity).apply { orientation = LinearLayout.VERTICAL }
    private var entered = false
    var failed = false
        private set
    /** Slow push-in on the art while the player waits (console launch screens); stops at the hand-over. */
    private var drift: android.animation.Animator? = null

    init {
        gameLayer.setSessionCovered(true)
        setBackgroundColor(LunetStyle.background)
        isClickable = true
        addView(art, LayoutParams(-1, -1))
        addView(scrim, LayoutParams(-1, -1))
        poster.addView(posterImage, LayoutParams(-1, -1))
        poster.addView(posterLetter, LayoutParams(-1, -1))
        addView(poster, LayoutParams(-2, -2, Gravity.END or Gravity.CENTER_VERTICAL))
        applyArt(null)
        column.addView(LinearLayout(activity).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(LanGameBrand(activity), LinearLayout.LayoutParams(-2, -2))
            addView(kicker, LinearLayout.LayoutParams(-2, -2).apply { marginStart = dp(14) })
        })
        column.addView(title, LinearLayout.LayoutParams(-1, -2).apply { topMargin = dp(10) })
        column.addView(bar, LinearLayout.LayoutParams(-1, dp(5)).apply { topMargin = dp(22) })
        column.addView(label, LinearLayout.LayoutParams(-1, -2).apply { topMargin = dp(15) })
        scroll.addView(column, LayoutParams(-1, -2))
        foregroundPane.addView(scroll, LinearLayout.LayoutParams(-1, 0, 1f))
        val actions = activity.sessionActions(showSteam, alternate, secondary, cancel, details, report)
        foregroundPane.addView(actions, LinearLayout.LayoutParams(-1, -2).apply { topMargin = dp(8) })
        addView(foregroundPane, LayoutParams(-1, -1))
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val w = MeasureSpec.getSize(widthMeasureSpec)
        val h = MeasureSpec.getSize(heightMeasureSpec)
        val side = (w / 16).coerceAtMost(dp(68))
        val edge = (h / 14).coerceAtMost(dp(38))
        val narrow = w < dp(500)
        val cutout = rootWindowInsets?.displayCutout
        val start = maxOf(side, cutout?.safeInsetLeft ?: 0)
        val end = maxOf(side, cutout?.safeInsetRight ?: 0)
        foregroundPane.setPadding(start, maxOf(edge, cutout?.safeInsetTop ?: 0), end,
            maxOf(edge, cutout?.safeInsetBottom ?: 0))
        val compact = h < dp(400)
        val pad = dp(if (compact) 4 else 12)
        column.setPadding(0, pad, 0, pad)
        (title.layoutParams as LinearLayout.LayoutParams).topMargin = dp(if (compact) 6 else 10)
        (bar.layoutParams as LinearLayout.LayoutParams).topMargin = dp(if (compact) 12 else 22)
        (label.layoutParams as LinearLayout.LayoutParams).topMargin = dp(if (compact) 10 else 15)
        scroll.layoutParams.width = when {
            narrow -> -1
            compact && poster.visibility == GONE -> minOf(dp(540), w * 60 / 100)
            else -> minOf(dp(540), w * 53 / 100)
        }
        val wideTitle = !narrow && h >= dp(400)
        val max = if (wideTitle) 44 else 32
        if (title.autoSizeMaxTextSize != dp(max)) {
            title.setAutoSizeTextTypeUniformWithConfiguration(21, max, 1, android.util.TypedValue.COMPLEX_UNIT_DIP)
        }
        (poster.layoutParams as LayoutParams).apply {
            width = if (narrow) 0 else minOf(w / 4, h * 42 / 100, dp(240))
            height = width * 3 / 2
            rightMargin = maxOf(end, w / 10)
            bottomMargin = minOf(h / 10, dp(28))
        }
        super.onMeasure(widthMeasureSpec, heightMeasureSpec)
    }

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        if (!entered && visibility == VISIBLE) {
            entered = true
            playEntrance()
        }
        if (visibility == VISIBLE && !handedOver) startDrift()
    }

    override fun onDetachedFromWindow() {
        stopDrift()
        super.onDetachedFromWindow()
    }

    private fun playEntrance() {
        if (!ValueAnimator.areAnimatorsEnabled()) return
        val ease = HomeMotion.EASE.interpolator()
        column.alpha = 0.3f
        column.translationY = dp(12).toFloat()
        column.animate().alpha(1f).translationY(0f).setDuration(HomeMotion.SLOW_MS).setInterpolator(ease).start()
        poster.alpha = 0f
        poster.translationX = dp(24).toFloat()
        poster.animate().alpha(1f).translationX(0f).setStartDelay(HomeMotion.FAST_MS / 2).setDuration(HomeMotion.SLOW_MS)
            .setInterpolator(ease).start()
    }

    private fun startDrift() {
        // The poll calls reveal() repeatedly. A completed push-in must not snap back and replay.
        if (failed || drift != null || !ValueAnimator.areAnimatorsEnabled()) return
        art.scaleX = 1f; art.scaleY = 1f
        drift = android.animation.ObjectAnimator.ofPropertyValuesHolder(art,
            android.animation.PropertyValuesHolder.ofFloat(View.SCALE_X, 1f, DRIFT_SCALE),
            android.animation.PropertyValuesHolder.ofFloat(View.SCALE_Y, 1f, DRIFT_SCALE)).apply {
            duration = DRIFT_MS
            interpolator = android.view.animation.LinearInterpolator()
            start()
        }
    }

    private fun stopDrift() {
        drift?.cancel()
        drift = null
    }

    fun setKicker(text: String?) {
        kicker.text = text
        kicker.visibility = if (text.isNullOrBlank()) GONE else VISIBLE
    }

    /** KDE Plasma session ([DesktopTakeover]): kicker and title, plain art, no Steam client suggestion. */
    fun showDesktop() {
        setKicker(DesktopTakeover.kicker)
        setGame(DesktopTakeover.title)
        setArt(null)
        alternate.visibility = GONE
    }

    fun setGame(name: String?) {
        title.text = name?.takeIf { it.isNotBlank() } ?: HomeUiText.desktopTitle
        title.tooltipText = title.text
        if (art.drawable !is android.graphics.drawable.BitmapDrawable) applyArt(null)
    }

    /**
     * Cover for the right side. With a bitmap (the session activity's cached Steam hero) it is shown
     * as is. With null the plain gradient (plus the initial block) shows at once and, for a Steam
     * app id in the activity's [LinuxSessionActivity.EXTRA_GAME], a background thread tries the home
     * page's cached tall cover and then the public CDN hero through [SteamCoverStore]. Nothing here
     * waits for art: the layer reveals and hands over on its own schedule.
     */
    fun setArt(bitmap: Bitmap?) {
        val generation = ++artGeneration
        applyArt(bitmap)
        if (bitmap == null) findCover(generation)
    }

    private fun findCover(generation: Int) {
        val appId = TakeoverArt.steamAppId(host.intent?.getStringExtra(LinuxSessionActivity.EXTRA_GAME)) ?: return
        Thread({
            val store = SteamCoverStore(host)
            val hero = store.file(appId, SteamCoverStore.Kind.Hero)
            when {
                // Cached hero: the session activity decodes and passes that one itself.
                hero.isFile && hero.length() >= 32 -> store.shutdown()
                else -> {
                    val portrait = runCatching { store.cachedBitmap(appId, SteamCoverStore.Kind.Portrait) }.getOrNull()
                    if (portrait != null) {
                        store.shutdown()
                        deliverCover(generation, appId, portrait)
                    } else {
                        store.load(appId, SteamCoverStore.Kind.Hero) { bitmap ->
                            store.shutdown()
                            if (bitmap != null) deliverCover(generation, appId, bitmap)
                        }
                    }
                }
            }
        }, "lunet-takeover-cover").apply { isDaemon = true }.start()
    }

    private fun deliverCover(generation: Int, appId: String, bitmap: Bitmap) {
        host.runOnUiThread {
            if (generation != artGeneration) return@runOnUiThread
            if (!TakeoverArt.canApplyResult(appId, host.intent?.getStringExtra(LinuxSessionActivity.EXTRA_GAME)?.trim(),
                    hostFinishing = host.isFinishing, hostDestroyed = host.isDestroyed)) return@runOnUiThread
            applyArt(bitmap)
        }
    }

    private fun applyArt(bitmap: Bitmap?) {
        val mode = TakeoverArt.mode(bitmap?.width ?: 0, bitmap?.height ?: 0, title.text?.toString())
        art.animate().cancel()
        art.alpha = TakeoverArt.backdropAlpha(mode)
        if (bitmap != null) art.setImageBitmap(bitmap)
        else art.setImageDrawable(GradientDrawable().apply {
            gradientType = GradientDrawable.RADIAL_GRADIENT
            setGradientCenter(0.78f, 0.41f)
            gradientRadius = resources.displayMetrics.widthPixels * 0.55f
            colors = intArrayOf(LunetStyle.border, LunetStyle.panel, LunetStyle.background)
        })
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            art.setRenderEffect(if (mode == TakeoverArtMode.Poster)
                RenderEffect.createBlurEffect(dp(24).toFloat(), dp(24).toFloat(), Shader.TileMode.CLAMP) else null)
        }
        scrim.background = GradientDrawable(GradientDrawable.Orientation.LEFT_RIGHT, HomePalette.launch)
        when (mode) {
            TakeoverArtMode.Poster -> {
                poster.background = null
                posterImage.setImageBitmap(bitmap)
                posterImage.visibility = VISIBLE
                posterLetter.visibility = GONE
                poster.visibility = VISIBLE
            }
            TakeoverArtMode.Monogram -> {
                posterImage.setImageDrawable(null)
                posterImage.visibility = GONE
                poster.background = CoverDrawable(title.text.toString())
                posterLetter.text = TakeoverArt.monogram(title.text?.toString())
                posterLetter.visibility = VISIBLE
                poster.visibility = VISIBLE
            }
            TakeoverArtMode.Backdrop, TakeoverArtMode.Plain -> {
                posterImage.setImageDrawable(null)
                poster.visibility = GONE
            }
        }
        if (bitmap != null && isShown && !handedOver && ValueAnimator.areAnimatorsEnabled()) {
            art.alpha = 0f
            art.animate().alpha(TakeoverArt.backdropAlpha(mode)).setDuration(HomeMotion.BASE_MS)
                .setInterpolator(HomeMotion.EASE.interpolator()).start()
        }
    }

    fun showStep(state: TakeoverState) {
        if (failed || secondary.visibility == VISIBLE) clearFailure()
        reveal()
        if (state == shownStep && bar.visibility == VISIBLE) return
        val previous = shownStep
        shownStep = state
        if (state.canShowSteam != (showSteam.visibility == VISIBLE)) {
            showSteam.visibility = if (state.canShowSteam) VISIBLE else GONE
            if (state.canShowSteam && cancel.hasFocus()) showSteam.requestFocus()
        }
        val headline = state.label.substringBefore('\n')
        val detail = state.label.substringAfter('\n', "")
        label.text = statusText(headline, detail, LunetStyle.foreground,
            state.percent)
        bar.visibility = VISIBLE
        bar.isIndeterminate = state.percent == null
        state.percent?.let {
            val increasing = previous != null && previous.label == state.label &&
                previous.percent != null && it > previous.percent
            bar.setProgress(it, increasing && ValueAnimator.areAnimatorsEnabled())
        }
        // Only the actual status changes the presentation. A percentage update keeps the text still.
        if (previous?.label != state.label) changeStatus()
    }

    private fun setCancelAction(label: String, icon: Int = R.drawable.ic_close) {
        cancel.setImageResource(icon)
        cancel.contentDescription = label
        cancel.tooltipText = label
    }

    private fun showAction(text: String, icon: Int, action: () -> Unit) {
        val primary = alternate.visibility != VISIBLE
        LunetStyle.pageAction(secondary, icon, primary)
        secondary.text = text
        secondary.setOnClickListener { action() }
        secondary.visibility = VISIBLE
    }

    fun clearFailure() {
        failed = false
        alternate.visibility = GONE
        secondary.visibility = GONE
        secondary.setOnClickListener(null)
        details.visibility = GONE
        details.setOnClickListener(null)
        setCancelAction(HomeUiText.takeoverCancel)
    }

    /** Bind the player explanation and its action together, including errors before the first poll. */
    fun showError(
        error: TakeoverError,
        diagnostic: String?,
        suggestSteam: Boolean,
        onRecovery: (SessionRecovery) -> Unit,
    ) {
        clearFailure()
        failed = true
        showSteam.visibility = GONE
        reveal()
        stopDrift()
        shownStep = null
        val body = if (suggestSteam && !error.steamClient) {
            error.body + "\n" + HomeUiText.takeoverTrySteamClient
        } else error.body
        label.text = statusText(error.title, body, LunetStyle.danger)
        changeStatus()
        bar.visibility = GONE
        setCancelAction(HomeUiText.takeoverBack, R.drawable.ic_back)
        alternate.visibility = if (suggestSteam) VISIBLE else GONE
        val recovery = error.recovery
        if (recovery != null) {
            val icon = when (recovery) {
                SessionRecovery.Retry -> R.drawable.ic_rescan
                SessionRecovery.Components -> R.drawable.ic_package
                SessionRecovery.ImportImage -> R.drawable.ic_folder
                is SessionRecovery.Repair -> R.drawable.ic_settings
            }
            showAction(recovery.label, icon) { onRecovery(recovery) }
        }
        if (!diagnostic.isNullOrBlank()) {
            details.visibility = VISIBLE
            details.setOnClickListener {
                val diagnosis = GuestErrorDiagnoser.diagnose(diagnostic)?.details()
                LunetSheet(host, uiText(R.string.session_diagnostic_details)).text(listOfNotNull(diagnosis, diagnostic).joinToString("\n\n")).show()
            }
        }
        when {
            suggestSteam -> alternate.requestFocus()
            recovery != null -> secondary.requestFocus()
            else -> cancel.requestFocus()
        }
    }

    fun showImagePicker(message: String, chooseFile: () -> Unit) {
        showMessage(message)
        bar.visibility = GONE
        setCancelAction(HomeUiText.close)
        showAction(uiText(R.string.session_choose_file), R.drawable.ic_folder, chooseFile)
        secondary.requestFocus()
    }

    fun showMessage(message: String) {
        clearFailure()
        showSteam.visibility = GONE
        reveal()
        shownStep = null
        if (label.text.toString() != message) {
            label.text = message
            changeStatus()
        }
        bar.visibility = VISIBLE
        bar.isIndeterminate = true
    }

    private var shownStep: TakeoverState? = null

    fun reveal() {
        animate().cancel()
        handedOver = false
        alpha = 1f
        if (visibility != VISIBLE) {
            gameLayer.setSessionCovered(true)
            visibility = VISIBLE
            onCoverChanged(true)
        }
        if (isAttachedToWindow) startDrift()
    }

    fun hideNow() {
        animate().cancel()
        stopDrift()
        uncoverGame()
    }

    private fun uncoverGame() {
        if (visibility == GONE) return
        visibility = GONE
        gameLayer.setSessionCovered(false)
        onCoverChanged(false)
    }

    /** Short fade, then the guest Surface is all that is left. */
    fun handOver(done: () -> Unit) {
        if (handedOver) return
        handedOver = true
        animate().cancel()
        stopDrift()
        fun finish() {
            if (!handedOver) return
            uncoverGame()
            done()
        }
        if (!isAttachedToWindow || !ValueAnimator.areAnimatorsEnabled()) finish()
        else animate().alpha(0f).setDuration(FADE_MS).setInterpolator(HomeMotion.EASE.interpolator())
            .withEndAction { finish() }.start()
    }

    private fun statusText(headline: String, detail: String, color: Int, percent: Int? = null) =
        SpannableStringBuilder(headline).apply {
            val flags = Spanned.SPAN_EXCLUSIVE_EXCLUSIVE
            setSpan(StyleSpan(Typeface.BOLD), 0, length, flags)
            setSpan(ForegroundColorSpan(color), 0, length, flags)
            if (percent != null) {
                val from = length
                append("   $percent%")
                setSpan(ForegroundColorSpan(LunetStyle.accent), from, length, flags)
            }
            if (detail.isNotEmpty()) {
                val from = length
                append('\n').append(detail)
                setSpan(RelativeSizeSpan(0.9f), from, length, flags)
            }
        }

    private fun changeStatus() {
        scroll.scrollTo(0, 0)
        label.animate().cancel()
        label.alpha = 1f
        label.translationY = 0f
        if (isLaidOut && ValueAnimator.areAnimatorsEnabled()) {
            label.alpha = 0.45f
            label.translationY = dp(4).toFloat()
            label.animate().alpha(1f).translationY(0f).setDuration(HomeMotion.FAST_MS)
                .setInterpolator(HomeMotion.EASE.interpolator()).start()
        }
    }

    companion object {
        const val FADE_MS = 160L
        /** Art push-in: 6% over 24 s, slow enough to read as calm rather than as movement. */
        const val DRIFT_SCALE = 1.06f
        const val DRIFT_MS = 24_000L
    }
}
