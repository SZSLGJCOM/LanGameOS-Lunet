package com.langame.lunet

import android.app.Activity
import android.app.ActivityManager
import android.content.ActivityNotFoundException
import android.content.Intent
import android.graphics.Color
import android.graphics.Typeface
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.Gravity
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.LinearLayout.LayoutParams as RowParams
import android.widget.ScrollView

/** The banner must not infer a failure from translated text or a player-supplied host name. */
internal enum class HomeNotice { Hidden, Failure, Disconnected, Paused }

/** Only in-memory UI state survives a language change. Never retain a View, Activity or connection. */
internal data class HomeNavigation(
    val tab: SystemTab,
    val library: LibraryFilter?,
    val origin: SystemTab,
    val selectedKey: String?,
    val discoveryKey: String?,
    val scrollY: Int,
    val query: String,
    val favoritesOnly: Boolean,
    val settingsOpen: Boolean,
)

/** Owns page selection, focus and launch decisions across the wall, libraries and system tabs. */
internal class LunetHomeView(
    private val activity: Activity,
    connect: () -> Unit,
    addHost: () -> Unit,
    settings: () -> Unit,
    hostDetails: () -> Unit,
    selectHost: (String) -> Unit = {},
) : FrameLayout(activity) {
    private val homeLaunch = HomeLaunchDispatch()
    private val main = Handler(Looper.getMainLooper())
    internal val focusPolicy = HomeFocusPolicy()
    private var desktopKind = HomeUiFormat.DesktopKind.Checking
    private val localUnsupported get() = desktopKind == HomeUiFormat.DesktopKind.Unsupported
    /** Last [refreshDesktopStatus] probe; used only for Unsupported status and sheet copy. */
    private var lastDesktopProbe: GpuProbeResult? = null
    private var busy = false
    /** Header tab; see [SystemTab]. */
    private var tab = SystemTab.Home
    private var launchedArcade: ArcadeGame? = null
    private val arcade: ArcadeTab by lazy {
        ArcadeTab(activity, controls, { libraryGrid(toolbar = true) }, ::launchArcade) {
            if (tab == SystemTab.Arcade || (tab == SystemTab.Home && detailKey == null &&
                    (library == null || library == LibraryFilter.All || library == LibraryFilter.Arcade))) {
                refreshPage()
            }
        }
    }
    /** 「全部游戏」 page shown in the 首页 tab (null: the wall). */
    private var library: LibraryFilter? = null
    /** Store tabs keep the system header and shoulder buttons, even when showing the shared grid. */
    private val activeLibrary get() = tab.storeLibrary ?: library
    private var detailKey: String? = null
    private var libraryOrigin = SystemTab.Home
    private val hint = HintBar(activity).apply { visibility = GONE }
    private val libraryCycleLabel get() = if (library == null) uiText(R.string.library_cycle) else uiText(R.string.library_source)
    private val controls = HomeActions(activity) { label ->
        hint.hint = uiText(R.string.library_hint, label, libraryCycleLabel)
    }
    private val browser = LibraryBrowser(activity, controls) {
        renderSource()
        bindImportNotice()
        applyFocusPolicy()
    }
    private val pageHeader = FrameLayout(activity)
    private var detailFavorite: View? = null
    /** Pages without inline import controls use the Steam fallback so the import strip stays visible. */
    private val source: HomeSource
        get() = when (tab) {
            SystemTab.Stream -> HomeSource.Stream
            SystemTab.Epic -> HomeSource.Epic
            SystemTab.Home -> when (library) {
                LibraryFilter.Local -> HomeSource.Local
                LibraryFilter.Epic -> HomeSource.Epic
                LibraryFilter.Gog -> HomeSource.Gog
                else -> HomeSource.Steam
            }
            else -> HomeSource.Steam
        }
    /** Only the Linux tab requires the desktop image. */
    private val desktopInstall: DesktopInstall = ComponentDesktopInstall(activity)
    private var desktopInstallWatch: AutoCloseable? = null
    private var wallOrder = WallOrder(emptyList(), 0, 0)
    private var wallIndex = 0
    private var wallKey: String? = null
    private var discoveryKey: String? = null
    private val wallTiles = mutableListOf<WallTile>()
    /** Rail of the wall on screen; its ring follows the selected card. */
    private var wallRail: WallRail? = null
    private var wallHeroShown = false
    /** Loading placeholders are on screen ([renderWallSkeleton]); the wall fades in over them. */
    private var wallSkeletonShown = false
    /** The first Steam listing came back (possibly empty); until then an empty wall is not known to be empty. */
    private var steamLoaded = false
    private var scanningSteam = false
    private var entryDefault: View? = null
    private var firstLibraryTile: View? = null
    private var steamGames = emptyList<SteamGame>()
    private val downloads = SteamDownloads(activity, { action, dir ->
        startSteam(null, direct = false, action = action, clientDir = dir)
    }, { reloadSteam() })
    private val previousFileCount by lazy { LocalGameStore(activity).previousFileCount() }
    private val titleRecent = TitleRecentStore(activity)
    /** Local / Epic listings of [TitleLibraryLocations]; null until the first scan of that tab. */
    private val titleScans = mutableMapOf<TitleSource, TitleScan>()
    private val titleScanning = mutableSetOf<TitleSource>()
    private var epicRefreshOnReturn = false
    private val epicStore = EpicStoreSheet(activity, { scanTitles(TitleSource.Epic) }) { title, name, action ->
        // The client control entry carries no playable EXE and never enters the recent-games list.
        val install = action.info.installation?.directory?.absolutePath.orEmpty()
        launchTitle(TitleRow(TitleSource.Epic, title.libraryDir, title.id, name, install), action)
    }
    /** Session types whose components are ready (from [refreshDesktopStatus]). */
    private var gameSetup: GameRuntimeSetup? = null
    private var statusGeneration = 0

    val status = LunetStyle.text(activity, "", 12f, LunetStyle.secondary).apply {
        maxLines = 2
        accessibilityLiveRegion = ACCESSIBILITY_LIVE_REGION_POLITE
        visibility = GONE
    }
    private val content = FrameLayout(activity)
    private val stage = HomeStage(activity)
    private val body = LinearLayout(activity).apply { orientation = LinearLayout.VERTICAL }
    private var heroBoundKey: String? = null
    private val artwork = HomeArtwork(
        activity, main, stage, wallTiles,
        selection = {
            if (wallHeroShown && wallRail?.browsing != true) wallTiles.getOrNull(wallIndex) else null
        },
        busy = { busy },
    )
    private val lifecycleWatch = object : android.app.Application.ActivityLifecycleCallbacks {
        override fun onActivityPaused(a: Activity) {
            if (a !== activity) return
            homeLaunch.pause()
            artwork.stop(HeroVideoStop.Pause)
        }

        override fun onActivityStopped(a: Activity) {
            if (a !== activity) return
            homeLaunch.pause()
            artwork.stop(HeroVideoStop.Pause)
            if (tab == SystemTab.Linux) desktopInstall.pauseOnLeave()
        }

        override fun onActivityResumed(a: Activity) {
            if (a !== activity) return
            homeLaunch.resume()
            prepareBundledDesktop()
            if (epicRefreshOnReturn && isAttachedToWindow) {
                epicRefreshOnReturn = sessionLive()
                scanTitles(TitleSource.Epic)
            }
            launchedArcade?.let { game ->
                launchedArcade = null
                if (titleRecent.startedAt(game) > 0L) wallKey = game.wallKey
                refreshPage()
            }
            post { artwork.resumePrefetch(); artwork.resumeVideo() }
        }
        override fun onActivityCreated(a: Activity, b: Bundle?) = Unit
        override fun onActivityStarted(a: Activity) = Unit
        override fun onActivitySaveInstanceState(a: Activity, b: Bundle) = Unit
        override fun onActivityDestroyed(a: Activity) {
            if (a === activity) {
                homeLaunch.close()
                artwork.prefetch.cancel()
            }
        }
    }
    private val heroMoreButton = LunetStyle.icon(activity, R.drawable.ic_collection, uiText(R.string.library_details)) {
        selectedCard()?.let(::openDetails)
    }.apply { tag = "hero-more" }
    private val heroPlay = LunetStyle.button(activity, "") { launchSelected() }
    private val playOnPc = LunetStyle.icon(activity, R.drawable.ic_display, HomeUiText.streamTitle) {
        val game = selectedCard()?.steam
        if (game != null && streamTab.hasSelection && activity is MainActivity) activity.streamSteamGame(game.appId, game.title)
        else selectTab(SystemTab.Stream)
    }.apply { tag = "hero-stream" }
    private val addGameIntro get() = if (localUnsupported) HomeUiText.wallEmptyStreaming else HomeUiText.wallEmptyBody
    private val addGameButton = LunetStyle.pageAction(
        LunetStyle.button(activity, HomeUiText.addGame) { selectTab(SystemTab.Home, LibraryFilter.All) },
        R.drawable.ic_folder,
    ).apply { tag = "wall-add-game" }
    private val showcase = HomeShowcase(activity,
        HomeActions(activity, ::showWallHint).row(heroPlay, addGameButton, playOnPc, heroMoreButton).apply {
            (addGameButton.layoutParams as RowParams).marginStart = dp(8)
        })
    private var importControls: LibraryImportControls? = null
    private val importListener = object : ImportJobListener {
        override fun onProgress(source: TitleSource, text: String, cancelling: Boolean) {
            bindImportControls()
            bindImportNotice()
        }

        override fun onFinished(result: ImportReport) {
            // The activity may have changed between receiving the result and displaying it.
            main.post {
                if (isAttachedToWindow) finishImport(result) else HomeImportJobs.deliver(result)
            }
        }
    }
    /** One line after the startup sweep removed leftovers of an import cut off by a process death. */
    private val leftoverNote = LunetStyle.text(activity, "", 13f, LunetStyle.secondary).apply {
        tag = "import-leftover-note"
        setPadding(dp(4), 0, dp(4), 0)
        visibility = GONE
    }
    /** 「另一页正在导入」 strip under the header; see [HomeImport.notice]. */
    private var importNoticeTarget: HomeSource? = null
    /** Content view focus left when it moved up onto the strip; ↓ from the strip returns there. */
    private var noticeReturn: View? = null
    private val importNoticeTitle = LunetStyle.text(activity, "", 15f, LunetStyle.success).apply {
        typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
    }
    private val importNoticeDetail = LunetStyle.text(activity, "", 13f, LunetStyle.secondary)
    private val importNoticeButton = LunetStyle.button(activity, HomeUiText.importNoticeOpen) { importNoticeTarget?.let(::openImportPage) }.apply {
        tag = "import-notice-open"
        LunetStyle.pageAction(this, R.drawable.ic_arrow, primary = false)
    }
    private val importNotice = LinearLayout(activity).apply {
        tag = "import-notice"
        gravity = Gravity.CENTER_VERTICAL
        background = LunetStyle.shape(activity, LunetStyle.panel, 16)
        setPadding(dp(18), dp(8), dp(14), dp(8))
        visibility = GONE
        val text = LinearLayout(activity).apply { orientation = LinearLayout.VERTICAL }
        text.addView(importNoticeTitle)
        text.addView(importNoticeDetail, RowParams(-1, -2).apply { topMargin = dp(2) })
        addView(text, RowParams(0, -2, 1f))
        addView(importNoticeButton, RowParams(-2, dp(LunetStyle.TOOL_DP)))
    }
    private val titleActions = HomeTitleActions(activity, main, artwork.localCovers, ::scanTitles, ::refreshTitles)
    private val importFlow = HomeImportFlow(activity, this, main, ::launchTitle, titleActions, ::scanTitles)
    private val sessions = HomeSessions(activity, artwork, connect, addHost)
    // Keep the static vector rasters across page rebuilds without retaining the page views.
    private val libraryArt by lazy { activity.getDrawable(R.drawable.lunet_library) }
    private val desktopArt by lazy { activity.getDrawable(R.drawable.lunet_desktop) }
    private val streamTab = StreamTab(activity, controls, connect, addHost, hostDetails, selectHost)
    private val systemHeader = HomeHeader(
        activity,
        settings,
        openLibrary = {
            selectTab(SystemTab.Home, if (wallOrder.total > 0) browser.lastFilter else LibraryFilter.All)
        },
        onTabFocus = { hint.hint = HomeUiText.entryHint },
        onTab = {
            if (tab != it || library != null) selectTab(it)
            else if (focusPolicy.navigationActive) defaultFocusView()?.requestFocus()
        },
    )

    val updateNotice get() = systemHeader.updateNotice

    fun safeInsets(left: Int, top: Int, right: Int, bottom: Int) {
        val gutter = if (resources.configuration.screenWidthDp < 720) dp(16) else dp(28)
        body.setPadding(left + gutter, top + dp(6), right + gutter, bottom + dp(6))
    }

    init {
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
        isFocusableInTouchMode = true
        addView(stage, FrameLayout.LayoutParams(-1, -1))
        addView(body, FrameLayout.LayoutParams(-1, -1))
        body.addView(systemHeader, RowParams(-1, dp(48)))
        body.addView(pageHeader, RowParams(-1, dp(48)))
        body.addView(status, RowParams(-1, -2).apply { topMargin = dp(4) })
        body.addView(importNotice, RowParams(-1, -2).apply { topMargin = dp(6) })
        body.addView(leftoverNote, RowParams(-1, -2).apply { topMargin = dp(4) })
        body.addView(content, RowParams(-1, 0, 1f).apply { topMargin = dp(4) })
        // The search keyboard can still be closing when filtered results are first bound.
        content.addOnLayoutChangeListener { _, l, t, r, b, oldL, oldT, oldR, oldB ->
            if (wallHeroShown && b - t != oldB - oldT) {
                wallRail?.let { rail ->
                    val height = railHeight(b - t)
                    if (rail.layoutParams.height != height) rail.layoutParams = rail.layoutParams.apply { this.height = height }
                }
            }
            val resized = r - l != oldR - oldL || ((browser.filtering || tab.storeLibrary != null) && b - t != oldB - oldT)
            if (resized && activeLibrary != null && detailKey == null) {
                post { if (activeLibrary != null && detailKey == null) refreshPage() }
            }
        }
        body.addView(hint, RowParams(-1, -2).apply { topMargin = dp(5) })
        selectTab(SystemTab.Home)
        post {
            arcade.ensureLoaded()
            sweepImportLeftovers()
            reloadSteam()
            scanAllTitles()
            focusPolicy.setGamepadConnected(HomeFocusPolicy.connectedGamepadPresent())
            applyFocusPolicy()
        }
    }

    internal fun navigation(settingsOpen: Boolean) = HomeNavigation(
        tab, library, libraryOrigin, if (activeLibrary == null) wallKey else browser.selectedKey,
        discoveryKey, browser.scrollY, browser.catalog.query, browser.catalog.onlyFavorites, settingsOpen,
    )

    internal fun restoreNavigation(state: HomeNavigation) {
        wallKey = state.selectedKey
        discoveryKey = state.discoveryKey
        selectTab(state.tab, state.library)
        libraryOrigin = state.origin
        if (activeLibrary != null) {
            browser.restore(state)
            refreshPage()
        }
    }

    /** Route imports and preview intents to their matching library or tab. */
    internal fun selectSource(next: HomeSource) = when (next) {
        HomeSource.Steam -> selectTab(SystemTab.Home)
        HomeSource.Local -> selectTab(SystemTab.Home, LibraryFilter.Local)
        HomeSource.Epic -> selectTab(SystemTab.Epic)
        HomeSource.Gog -> selectTab(SystemTab.Home, LibraryFilter.Gog)
        HomeSource.Stream -> selectTab(SystemTab.Stream)
    }

    /** [step]: the L1 / R1 step that asked for [next], so the page enters from that side. */
    internal fun selectTab(next: SystemTab, page: LibraryFilter? = null, step: Int? = null) {
        artwork.stop(HeroVideoStop.TabChanged)
        if (tab == SystemTab.Linux && next != SystemTab.Linux) desktopInstall.pauseOnLeave()
        val previousTab = tab
        val previousPage = library
        detailKey = null
        tab = next
        if (previousTab != tab) prepareBundledDesktop()
        library = if (next == SystemTab.Home) page else null
        if (tab.storeLibrary != null && previousTab != tab) browser.enter(wallKey)
        library?.let { filter ->
            if (previousPage == null) {
                libraryOrigin = previousTab
                browser.enter(wallKey)
            }
            if (previousPage != filter) browser.scrollY = 0
            browser.lastFilter = filter
        }
        updateBackHandler()
        if (tab != SystemTab.Home && activeLibrary == null) hint.hint = HomeUiText.entryHint
        systemHeader.select(tab, desktopInstall.state() is DesktopInstallState.Installing)
        renderSource()
        if (previousTab != tab || previousPage != library) enterPage(HomeMotion.pageDirection(previousTab.ordinal, tab.ordinal, step))
        // After the render: a strip that hides under focus hands it to the new page.
        bindImportNotice()
        applyFocusPolicy()
    }

    /** Only the incoming page moves so the new controls can take focus immediately. */
    private fun enterPage(direction: Int) {
        if (!content.isLaidOut || !android.animation.ValueAnimator.areAnimatorsEnabled()) return
        content.animate().cancel()
        content.alpha = 0.35f
        content.translationX = direction * dp(HomeMotion.PAGE_SHIFT_DP).toFloat()
        content.translationY = if (direction == 0) dp(HomeMotion.PAGE_RISE_DP).toFloat() else 0f
        content.animate().alpha(1f).translationX(0f).translationY(0f).setDuration(HomeMotion.BASE_MS)
            .setInterpolator(HomeMotion.EASE.interpolator()).start()
    }

    /**
     * Gamepad stops at the import strip between the header and the page ([HomeImport.noticeHop]);
     * every other move is the platform's own search.
     */
    override fun focusSearch(focused: View?, direction: Int): View? {
        if (wallHeroShown) {
            val tile = wallTiles.getOrNull(wallIndex)
            if (direction == FOCUS_UP && focused === tile && heroPlay.isEnabled) return heroPlay
            if (direction == FOCUS_DOWN && (focused === heroPlay || focused === addGameButton || focused === playOnPc || focused === heroMoreButton)) return tile
        }
        val native = if (direction == FOCUS_DOWN && systemHeader.focusedTab() != null) {
            defaultFocusView() ?: super.focusSearch(focused, direction)
        } else super.focusSearch(focused, direction)
        val dir = when (direction) {
            FOCUS_UP -> FocusDir.Up
            FOCUS_DOWN -> FocusDir.Down
            FOCUS_LEFT -> FocusDir.Left
            FOCUS_RIGHT -> FocusDir.Right
            else -> FocusDir.Other
        }
        val from = focusArea(focused)
        return when (HomeImport.noticeHop(from, dir, importNotice.isShown, focusArea(native))) {
            NoticeHop.Native -> native
            NoticeHop.Notice -> {
                noticeReturn = focused.takeIf { from == FocusArea.Content }
                importNoticeButton
            }
            NoticeHop.Tab -> headerTarget() ?: native
            NoticeHop.Return -> noticeExitView() ?: native
            NoticeHop.Stay -> focused
        }
    }

    private fun focusArea(view: View?): FocusArea {
        var v: View? = view ?: return FocusArea.Other
        while (v != null && v !== this) {
            when {
                v === importNotice -> return FocusArea.Notice
                v === content -> return FocusArea.Content
                v === pageHeader || v === systemHeader -> return FocusArea.Header
            }
            v = v.parent as? View
        }
        return FocusArea.Other
    }

    /** [HomeImport.noticeExit] as a view; null for the tab fallback when no tab is on screen. */
    private fun noticeExitView(): View? {
        val previous = noticeReturn?.takeIf { it.isShown && focusArea(it) == FocusArea.Content }
        val default = defaultFocusView()?.takeIf { it.isShown && it.isEnabled }
        return when (HomeImport.noticeExit(previous != null, default != null)) {
            NoticeExit.Previous -> previous
            NoticeExit.Default -> default
            NoticeExit.Tab -> headerTarget()
        }
    }

    private fun headerTarget(): View? = if (pageHeader.isShown) pageHeader.findViewWithTag("page-back")
        else systemHeader.button(tab).takeIf { it.isShown }

    internal fun defaultFocusView(): View? {
        if (detailKey != null) return entryDefault?.takeIf { it.isEnabled } ?: detailFavorite

        val carousel = when (tab) {
            SystemTab.Home -> if (library == null) wallTiles.getOrNull(wallIndex) else firstLibraryTile
            SystemTab.Steam, SystemTab.Epic -> firstLibraryTile
            SystemTab.Arcade, SystemTab.Linux, SystemTab.Stream -> entryDefault
        }
        return HomeFocusPolicy.pickDefaultFocus(carousel, importControls?.focusTarget(), entryDefault) {
            it.isShown && it.isEnabled
        } ?: headerTarget()
    }

    private val canGoBack get() = tab != SystemTab.Home || library != null || detailKey != null
    private var homeBack: android.window.OnBackInvokedCallback? = null

    // Only intercept Back below the wall. The activity owns Back while a stream is fullscreen.
    private fun updateBackHandler(active: Boolean = isAttachedToWindow && canGoBack) {
        if (android.os.Build.VERSION.SDK_INT < 33 || active == (homeBack != null)) return
        val dispatcher = activity.onBackInvokedDispatcher
        if (active) {
            val action = android.window.OnBackInvokedCallback { backToWall() }
            dispatcher.registerOnBackInvokedCallback(android.window.OnBackInvokedDispatcher.PRIORITY_DEFAULT, action)
            homeBack = action
        } else {
            homeBack?.let(dispatcher::unregisterOnBackInvokedCallback)
            homeBack = null
        }
    }

    internal fun backToWall(): Boolean {
        if (!canGoBack) return false
        when {
            detailKey != null -> {
                selectTab(tab, library)
                enterPage(0)
            }
            activeLibrary != null && browser.filtering -> browser.clearFilters()
            library != null -> selectTab(libraryOrigin)
            else -> selectTab(SystemTab.Home)
        }
        return true
    }

    override fun dispatchTouchEvent(event: MotionEvent): Boolean {
        // Release gamepad focus before the pressed control can consume the tap just to gain focus.
        if (event.actionMasked == MotionEvent.ACTION_DOWN && focusPolicy.navigationActive) {
            focusPolicy.onTouch()
            focusPolicy.applyTo(this, null)
        }
        val handled = super.dispatchTouchEvent(event)
        // Keep the hit targets in place until the gesture ends.
        if (event.actionMasked == MotionEvent.ACTION_UP || event.actionMasked == MotionEvent.ACTION_CANCEL) {
            if (!focusPolicy.navigationActive) hint.visibility = GONE
        }
        return handled
    }

    internal fun onGamepadKey(event: KeyEvent): Boolean {
        val becameActive = focusPolicy.onKey(event)
        if (becameActive) applyFocusPolicy()
        if (event.keyCode == KeyEvent.KEYCODE_BUTTON_B && canGoBack) {
            if (GamepadUi.isBack(event) && !event.isCanceled) backToWall()
            return true
        }
        // Consume both edges so Android cannot turn an unassigned X into a click.
        if (event.keyCode == KeyEvent.KEYCODE_BUTTON_X) {
            if (event.action == KeyEvent.ACTION_DOWN && event.repeatCount == 0) {
                secondaryAction(if (becameActive && wallHeroShown) defaultFocusView() else findFocus())
            }
            return true
        }
        if (event.action != KeyEvent.ACTION_DOWN) return false
        if (detailKey != null) return becameActive && event.keyCode in KeyEvent.KEYCODE_DPAD_UP..KeyEvent.KEYCODE_DPAD_RIGHT
        if (event.keyCode == KeyEvent.KEYCODE_BUTTON_Y) {
            if (event.repeatCount == 0) activeLibrary?.let(browser::search) ?: systemHeader.libraryButton.performClick()
            return true
        }
        when (event.keyCode) {
            KeyEvent.KEYCODE_BUTTON_L1 -> { cycleTab(-1); return true }
            KeyEvent.KEYCODE_BUTTON_R1 -> { cycleTab(1); return true }
            KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.KEYCODE_DPAD_RIGHT -> {
                // Up can land over a neighbouring tab without having opened it.
                val focused = systemHeader.focusedTab()
                if (focused != null) {
                    val step = if (event.keyCode == KeyEvent.KEYCODE_DPAD_LEFT) -1 else 1
                    selectTab(focused.step(step), step = step)
                    return true
                }
            }
        }
        return becameActive && event.keyCode in KeyEvent.KEYCODE_DPAD_UP..KeyEvent.KEYCODE_DPAD_RIGHT
    }

    private fun secondaryAction(focused: View?) {
        when {
            detailKey != null -> detailFavorite?.performClick()
            tab == SystemTab.Arcade && focused is HomeTile -> focused.performLongClick()
            activeLibrary != null && focused is HomeTile -> {
                browser.toggle(focused.card)
                refreshPage()
            }
            wallHeroShown && (focused is WallTile || showcase.hasFocus()) -> {
                val action = if (addGameButton.isShown) addGameButton else heroMoreButton
                if (action.isShown && action.isEnabled) action.performClick()
            }
        }
    }

    internal fun applyFocusPolicy() {
        // Button hints only while a gamepad drives the home; on touch they would only take height.
        val hintVisibility = if (focusPolicy.navigationActive) VISIBLE else GONE
        if (hint.visibility != hintVisibility) hint.visibility = hintVisibility
        // A horizontal step on the tab row must not move the next keystroke into the page.
        val onTabs = systemHeader.focusedTab() != null
        if (onTabs) hint.hint = HomeUiText.entryHint
        focusPolicy.applyTo(this, if (onTabs) systemHeader.button(tab) else defaultFocusView())
    }

    private fun cycleTab(delta: Int) {
        val filter = library
        if (filter == null) selectTab(tab.step(delta), step = delta)
        else selectTab(SystemTab.Home, filter.step(delta), step = delta)
    }

    private fun refreshPage() {
        renderSource()
        applyFocusPolicy()
    }

    private fun renderSource() {
        // The rail and its requests belong to the outgoing page.
        artwork.clearPage()
        content.removeAllViews()
        pageHeader.removeAllViews()
        detailFavorite = null
        wallTiles.clear()
        wallRail = null
        firstLibraryTile = null
        entryDefault = null
        importControls = null
        wallHeroShown = false
        val details = detailKey?.let { key ->
            val cards = if (tab == SystemTab.Epic) epicCards() else wallCards()
            cards.firstOrNull { it.key == key }
        }
        if (details == null && detailKey != null) {
            detailKey = null
            updateBackHandler()
        }
        val nested = library != null || details != null
        systemHeader.visibility = if (nested) GONE else VISIBLE
        pageHeader.visibility = if (nested) VISIBLE else GONE
        if (details != null) {
            renderDetails(details)
            return
        }
        if (tab != SystemTab.Home || library != null) {
            stage.page(tab, activeLibrary != null, streamTab.hasDevices)
        }
        when (tab) {
            SystemTab.Home -> library?.let(::renderLibrary) ?: renderWall()
            SystemTab.Steam, SystemTab.Epic -> renderLibrary(requireNotNull(tab.storeLibrary))
            SystemTab.Linux -> renderDesktop()
            SystemTab.Arcade -> {
                val page = content.addScrollPage()
                entryDefault = arcade.render(page) { pinLibraryActions(page, it) }
            }
            SystemTab.Stream -> entryDefault = streamTab.render(content, busy)
        }
    }

    internal fun onArcadePicked(data: Intent?) {
        // A recreated Activity also receives the result from the system picker.
        arcade.importSelection(data)
        if (tab != SystemTab.Arcade) selectTab(SystemTab.Arcade)
    }

    private fun launchArcade(game: ArcadeGame, lan: ArcadeLan? = null) {
        val start: () -> Unit = {
            homeLaunch.dispatch {
                activity.startActivity(ArcadeActivity.intent(activity, game, lan))
                launchedArcade = game
                arcade.rememberSelection(game.id)
                true
            }
        }
        withSpaceCheck { if (sessionLive()) confirmSwitch(start) else start() }
    }

    private fun epicCards() = titleScans[TitleSource.Epic]?.rows.orEmpty()
        .map { HomeWall.titleCard(it, titleRecent.startedAt(it)) }

    private fun wallCards(): List<WallCard> {
        val titles = TitleSource.entries.flatMap { titleScans[it]?.rows.orEmpty() }.filter { row ->
            row.epic?.let { it.imported || it.install?.complete == true } ?: true
        }
        return steamGames.map(HomeWall::steamCard) +
            titles.map { HomeWall.titleCard(it, titleRecent.startedAt(it)) } +
            arcade.libraryGames.orEmpty().map { HomeWall.arcadeCard(it, titleRecent.startedAt(it)) }
    }

    private fun selectedCard(): WallCard? = wallOrder.cards.getOrNull(wallIndex)

    /**
     * Wall: resume band (live session), hero (takes the rest of the height, so the rail always
     * shows) and the rail. Focus on a card selects it; A on the selected card starts it.
     */
    private fun renderWall() {
        wallOrder = HomeWall.home(wallCards(), wallLoading())
        val discovering = wallOrder.cards.firstOrNull()?.store != null
        wallIndex = HomeWall.reselect(wallOrder, if (discovering) discoveryKey else wallKey)
        if (wallOrder.cards.isEmpty()) {
            stage.page(tab, library = false, paired = false)
            hint.hint = HomeUiText.hintBar
            renderWallSkeleton()
            return
        }
        val page = content.addScrollPage().apply { setPadding(0, 0, 0, 0) }
        showcase.hasReturnBand = addReturnBand(page)
        (showcase.parent as? android.view.ViewGroup)?.removeView(showcase)
        page.addView(showcase, RowParams(-1, dp(HomeWall.HERO_MIN_DP), 1f))
        wallHeroShown = true
        val rail = WallRail(activity)
        wallRail = rail
        val divider = HomeWall.dividerAfter(wallOrder)
        val mixed = wallOrder.cards.any { it.source != wallOrder.cards.first().source }
        wallOrder.cards.forEachIndexed { index, card ->
            val tile = WallTile(activity, card, mixed,
                onClick = { if (index == wallIndex) launchSelected() else selectWall(index) },
                onFocused = { if (index != wallIndex) selectWall(index) else showWallHint() },
            ).apply { tag = "carousel-item-$index" }
            wallTiles += tile
            rail.add(tile, tile.cardWidth(index == wallIndex))
            tile.showSelected(index == wallIndex)
            artwork.loadWallArt(tile, index == wallIndex)
            if (divider != null && index == divider - 1) rail.addDivider()
        }
        wallTiles.getOrNull(wallIndex)?.let { rail.selectRing(it, animate = false) }
        if (!discovering) rail.add(allGamesTile(), dp(HomeWall.CARD_SELECTED_WIDTH_DP / 2))
        page.addView(rail, RowParams(-1, railHeight(content.height)).apply { topMargin = dp(HomeWall.HERO_RAIL_GAP_DP) })
        selectedCard()?.let(::bindWallHero)
        showWallHint()
        // The library arrived while the placeholders showed: let the wall dissolve in over them.
        if (wallSkeletonShown) {
            wallSkeletonShown = false
            page.alpha = 0f
            page.animate().alpha(1f).setDuration(HomeMotion.SLOW_MS).setInterpolator(HomeMotion.EASE.interpolator()).start()
        }
    }

    // Shrink the cover row when the gamepad hints take space. Below the minimum
    // the surrounding ScrollView still lets the player reach the whole card.
    private fun railHeight(available: Int) =
        (available - dp(HomeWall.HERO_MIN_DP) - dp(HomeWall.HERO_RAIL_GAP_DP)).coerceIn(dp(88), dp(HomeWall.RAIL_DP))

    /** Do not flash discovery while any personal library is still loading. */
    private fun wallLoading(): Boolean =
        !steamLoaded || arcade.libraryGames == null || TitleSource.entries.any { it !in titleScans }

    /**
     * The first scans are still running and nothing is known yet: placeholders in the wall's own
     * shape, instead of a 「还没有游戏」 page that turns into the wall a moment later.
     */
    private fun renderWallSkeleton() {
        val page = LinearLayout(activity).apply {
            orientation = LinearLayout.VERTICAL
            tag = "wall-loading"
            contentDescription = HomeUiText.wallLoading
            accessibilityLiveRegion = ACCESSIBILITY_LIVE_REGION_POLITE
        }
        if (sessionLive()) addResumeButton(page)
        page.addView(WallSkeleton(activity), RowParams(-1, 0, 1f))
        content.addView(page, FrameLayout.LayoutParams(-1, -1))
        wallSkeletonShown = true
    }

    /** Last rail tile: 「全部游戏（N）」 opens the libraries. */
    private fun allGamesTile(): View = FrameLayout(activity).apply {
        tag = "wall-all-games"
        contentDescription = HomeWall.allGamesLabel(wallOrder.total)
        setOnFocusChangeListener { _, focused ->
            if (focused) hint.hint = uiText(R.string.library_tab_hint, HomeUiText.wallAllGames)
        }
        val icon = context.getDrawable(R.drawable.ic_library)!!.mutate().apply {
            setTint(LunetStyle.secondary)
            setBounds(0, 0, dp(25), dp(25))
        }
        addView(LunetStyle.text(activity, HomeWall.allGamesLabel(wallOrder.total), 13f).apply {
            setCompoundDrawables(null, icon, null, null)
            compoundDrawablePadding = dp(9)
            typeface = Typeface.create(Typeface.DEFAULT, 600, false)
            gravity = Gravity.CENTER
            maxLines = 1
            importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
            setAutoSizeTextTypeUniformWithConfiguration(9, 13, 1, android.util.TypedValue.COMPLEX_UNIT_SP)
        }, FrameLayout.LayoutParams(-1, -2, Gravity.CENTER).apply { marginStart = dp(4); marginEnd = dp(4) })
        isClickable = true
        isFocusable = true
        isFocusableInTouchMode = LunetStyle.gamepadNavigation
        background = LunetStyle.interactive(activity, LunetStyle.glass, HomeWall.CARD_RADIUS_DP, borderColor = 0x25ffffff)
        LunetStyle.pressFeedback(this)
        setOnClickListener { selectTab(SystemTab.Home, LibraryFilter.All) }
    }

    private fun cardStatus(card: WallCard): String? {
        if (card.arcade != null || card.store != null) return null
        val managed = card.managedEpic
        val install = managed?.installStatus ?: card.blockedReason
        val device = when {
            localUnsupported && (card.steam != null || card.row?.source == TitleSource.Epic || card.launchable) ->
                if (lastDesktopProbe?.routeFailed == false) HomeUiText.heroUnsupported
                else HomeUiText.desktopUnsupportedCheckIncomplete
            card.launchable && desktopKind == HomeUiFormat.DesktopKind.Checking ->
                HomeUiText.desktopChecking
            else -> null
        }
        return listOfNotNull(device, install).joinToString(" · ").ifEmpty { null }
    }

    private fun bindWallHero(card: WallCard) {
        val changed = heroBoundKey != null && heroBoundKey != card.key
        heroBoundKey = card.key
        showcase.bind(card, cardStatus(card), changed)
        bindHeroButtons(card)
        artwork.showHero(card, wallTiles.getOrNull(wallIndex))
    }

    private fun bindPlay(button: android.widget.Button, card: WallCard) {
        fun bind(label: String, icon: Int) {
            if (button.text != label) {
                button.text = label
                LunetStyle.pageAction(button, icon, primary = card.store == null)
            }
            button.contentDescription = "$label ${card.title}"
        }

        button.isEnabled = !busy
        button.alpha = if (button.isEnabled) 1f else LunetStyle.disabledAlpha
        val epic = card.row?.epicAction
        when {
            card.arcade != null -> bind(activity.getString(R.string.arcade_library_start), R.drawable.ic_play)
            card.store != null -> bind(HomeUiText.viewStore, R.drawable.ic_arrow)
            localUnsupported && card.row?.source == TitleSource.Epic -> bind(HomeUiText.whyUnavailable, R.drawable.ic_info)
            epic != null -> bind(epic.label, when (epic) {
                EpicGameAction.Install -> R.drawable.ic_download
                EpicGameAction.Launch -> R.drawable.ic_play
                EpicGameAction.Library, EpicGameAction.Launcher -> R.drawable.ic_collection
            })
            !card.launchable && card.row?.let(LocalExePick::offersChoice) == true -> bind(uiText(R.string.library_choose_program), R.drawable.ic_folder)
            card.steam != null && !card.launchable && !localUnsupported -> bind(uiText(R.string.library_finish_install), R.drawable.ic_package)
            !card.launchable || localUnsupported -> bind(HomeUiText.whyUnavailable, R.drawable.ic_info)
            card.steam != null && steamAction == HomeUiFormat.SteamAction.InstallDriver ->
                bind(uiText(R.string.home_driver_play), R.drawable.ic_download)
            else -> bind(HomeUiText.startGame, R.drawable.ic_play)
        }
    }

    private fun bindHeroButtons(card: WallCard?) {
        if (card == null) return
        bindPlay(heroPlay, card)
        heroPlay.tag = when {
            card.arcade != null -> "start-arcade"
            card.store != null -> "view-store"
            else -> "start-steam"
        }
        addGameButton.visibility = if (card.store != null) VISIBLE else GONE
        if (card.store != null && addGameButton.tooltipText != addGameIntro) {
            addGameButton.tooltipText = addGameIntro
            addGameButton.contentDescription = uiText(R.string.action_and_hint, HomeUiText.addGame, addGameIntro)
        }
        playOnPc.visibility = if (card.steam != null && localUnsupported) VISIBLE else GONE
        playOnPc.isEnabled = !busy
        playOnPc.alpha = heroPlay.alpha
        heroMoreButton.visibility = if (card.store == null) VISIBLE else GONE
        if (heroPlay.isFocused || wallTiles.getOrNull(wallIndex)?.isFocused == true) showWallHint()
    }

    private fun showWallHint(action: CharSequence = heroPlay.text) {
        val secondary = heroMoreButton.isFocused || addGameButton.isFocused
        val shortcut = if (addGameButton.visibility == VISIBLE) HomeUiText.addGame else uiText(R.string.library_more)
        hint.hint = buildString {
            if (!busy || secondary) append("A $action · ")
            if (!secondary) append("X $shortcut · ")
            append(uiText(R.string.library_wall_hint))
        }
    }

    private fun selectWall(index: Int) {
        val card = wallOrder.cards.getOrNull(index) ?: return
        val tile = wallTiles.getOrNull(index) ?: return
        wallIndex = index
        if (card.store != null) discoveryKey = card.key else wallKey = card.key
        wallRail?.selectGame(tile, onBrowse = {
            artwork.stop(HeroVideoStop.SelectionChanged)
            showcase.bind(card, cardStatus(card), changed = false)
            bindHeroButtons(card)
        }, onSettled = {
            artwork.loadWallArt(tile, true)
            bindWallHero(card)
        })
    }

    /** Only library titles can reach the local launch path. */
    private fun launchSelected() {
        val card = selectedCard() ?: return
        if (busy) return
        card.store?.let { game ->
            try {
                activity.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(game.url)))
            } catch (_: ActivityNotFoundException) {
                LunetSheet(activity, game.title).text(HomeUiText.storeUnavailable).show()
            }
            return
        }
        if (heroPlay.isEnabled) play(card)
    }

    private fun play(card: WallCard) {
        if (busy) return
        card.arcade?.let { launchArcade(it); return }
        card.steam?.let { startSteam(it, direct = false) }
        card.row?.let { row ->
            if (!card.launchable && LocalExePick.offersChoice(row)) titleActions.pickProgram(row)
            else launchTitle(row)
        }
    }

    private fun openDetails(card: WallCard) {
        if (card.store != null) return
        artwork.prefetch.cancel()
        detailKey = card.key
        if (activeLibrary != null) browser.selectedKey = card.key
        updateBackHandler()
        renderSource()
        bindImportNotice()
        enterPage(0)
        applyFocusPolicy()
    }

    private fun renderDetails(card: WallCard) {
        val backLabel = tab.storeLibrary?.label ?: if (library != null) HomeUiText.gameLibrary else HomeUiText.tabHome
        val back = browser.backButton(uiText(R.string.library_back_to, backLabel)) { backToWall() }
        val backSize = dp(LunetStyle.TOOL_DP)
        pageHeader.addView(back, FrameLayout.LayoutParams(backSize, backSize))
        val primary = LunetStyle.button(activity, "") { play(card) }.apply {
            tag = "detail-play"
            bindPlay(this, card)
        }
        primary.isFocusedByDefault = primary.isEnabled
        fun showHint(action: CharSequence) {
            val favorite = detailFavorite ?: return
            hint.hint = buildString {
                append("A $action")
                if (!favorite.isFocused) append(" · X ${favorite.contentDescription}")
                if (!back.isFocused) append(uiText(R.string.library_back_hint))
            }
        }
        val favorite = browser.favoriteButton(card) {
            showHint(if (primary.isFocused) primary.text else findFocus()?.contentDescription ?: primary.text)
        }
        detailFavorite = favorite
        entryDefault = primary
        showHint(primary.text)
        val tools = mutableListOf<View>()
        fun tool(id: String, label: String, icon: Int, enabled: Boolean = true, onClick: () -> Unit) {
            tools += LunetStyle.icon(activity, icon, label, onClick).apply {
                tag = "detail-$id"
                isEnabled = enabled
                if (!enabled) alpha = LunetStyle.disabledAlpha
            }
        }
        val profile = if (card.steam != null) HomeReadiness.profileName(GuestSessionType.STEAM) else "vkcube"
        val clientReady = !busy && desktopKind != HomeUiFormat.DesktopKind.Checking
        card.steam?.let { game ->
            tool("stream", HomeUiText.streamTitle, R.drawable.ic_display, !busy) {
                if (activity is MainActivity) activity.streamSteamGame(game.appId, game.title)
            }
            if (localUnsupported) return@let
            tool("direct", uiText(R.string.library_steam_direct), R.drawable.ic_play, clientReady) { startSteam(game, direct = true) }
            if (SteamClientAction.validAppId(game.appId)) {
                tool("steam-input", "Steam Input", R.drawable.ic_input_pad, clientReady) {
                    showSteamInput(activity, game) { action ->
                        if (action == null) startSteam(game, direct = false)
                        else startSteam(null, direct = false, action = action, clientDir = game.steamDir)
                    }
                }
            }
        }
        val managed = card.managedEpic
        val direct = card.row?.takeIf { managed == null || managed.install?.complete == true }?.directTitle()
        val gameId = card.steam?.appId ?: direct?.settingsKey()
        if (activity is MainActivity && gameId != null && TransferTitle.of(gameId, direct) != null) {
            tool("lan", uiText(R.string.library_lan), R.drawable.ic_players) {
                PcGameLan.show(activity, gameId, activity::withLocalNetwork)
            }
            tool("saves", uiText(R.string.library_saves), R.drawable.ic_save_archive) { GameSettingsSheet.showSaves(activity, profile, card) }
        }
        card.steam?.let { game ->
            tool("settings", HomeUiText.wallSettings, R.drawable.ic_settings) { openSteamSettings(game) }
        }
        card.row?.let { row ->
            if (!localUnsupported && row.source == TitleSource.Epic && activity is MainActivity &&
                row.epicAction?.opensManagement != true) {
                tool("epic-client", if (managed != null) uiText(R.string.library_manage_downloads) else uiText(R.string.library_epic_launch), R.drawable.ic_collection, clientReady) {
                    if (managed != null) epicStore.game(row, primary = false)
                    else EpicClientSheet.show(activity, row) { action -> launchTitle(row, action) }
                }
            }
            if (row.launchable) tool("settings", HomeUiText.wallSettings, R.drawable.ic_settings) {
                val title = row.directTitle()
                GameSettingsSheet(activity, profile, title.settingsKey(), row.title,
                    installDir = row.installDir, direct = title, machine = row.machine) { launchTitle(row) }.show()
            }
            if (managed == null) tool("manage", HomeUiText.manageTitle, R.drawable.ic_more) { titleActions.showOptions(row) }
        }
        val description = card.arcade?.let { game ->
            tool("cover", uiText(R.string.library_cover), R.drawable.ic_cover) {
                arcade.coverMenu(game) {
                    if (detailKey == card.key) refreshPage()
                }
            }
            val controls = activity.getString(R.string.arcade_library_controls, game.players, game.buttons)
            val duplicate = arcade.libraryGames.orEmpty().count { it.displayTitle == game.displayTitle } > 1
            val file = if (duplicate) java.io.File(game.path).name else null
            listOfNotNull(controls, game.board, file).joinToString(" · ")
        } ?: managed?.let {
            val size = it.install?.size?.takeIf { bytes -> bytes > 0 }
                ?.let { bytes -> android.text.format.Formatter.formatFileSize(activity, bytes) }
            listOfNotNull(cardStatus(card), size).joinToString(" · ")
        } ?: cardStatus(card)
        val actions = HomeActions(activity, ::showHint)
        actions.bind(back)
        val warning = card.arcade == null && (localUnsupported || card.needsAttention)
        val details = GameDetailsView(activity, card, description, warning, actions.row(primary, favorite),
            if (tools.isEmpty()) null else actions.row(*tools.toTypedArray()))
        content.addView(details, FrameLayout.LayoutParams(-1, -1))
        artwork.loadDetails(card, details, content)
    }

    private fun openSteamSettings(game: SteamGame) {
        GameSettingsSheet(activity, HomeReadiness.profileName(GuestSessionType.STEAM),
            game.appId, game.title, steamDir = game.steamDir) { startSteam(game, direct = false) }.show()
    }

    private val steamAction get() = HomeUiFormat.steamAction(
        desktopKind, gameSetup?.needsDriver == true, lastDesktopProbe?.routeFailed != false,
    )

    private fun steamEntry(empty: Boolean): View {
        val button = when (steamAction) {
            HomeUiFormat.SteamAction.InstallDriver ->
                LunetStyle.pageAction(activity, R.drawable.ic_download, uiText(R.string.home_install_driver), action = ::enterSteamBigPicture)
            HomeUiFormat.SteamAction.Retry ->
                LunetStyle.pageAction(activity, R.drawable.ic_rescan, uiText(R.string.library_recheck), action = ::refreshDesktopStatus)
            HomeUiFormat.SteamAction.Stream ->
                LunetStyle.pageAction(activity, R.drawable.ic_display, HomeUiText.streamTitle, showLabel = empty) { selectTab(SystemTab.Stream) }
            HomeUiFormat.SteamAction.Open ->
                LunetStyle.pageAction(activity, R.drawable.ic_play,
                    if (empty) HomeUiText.openSteamInstall else HomeUiText.steamEntryEnter,
                    showLabel = empty, action = ::enterSteamBigPicture)
        }
        return button.apply { tag = "steam-entry" }
    }

    private fun renderAddGames(page: LinearLayout) {
        val notice = HomeWall.emptyEyebrow(titleScanning.isNotEmpty()) ?: when (desktopKind) {
            HomeUiFormat.DesktopKind.Unsupported -> unsupportedExplain().status
            HomeUiFormat.DesktopKind.NeedComponents -> HomeUiText.desktopNeedComponents
            else -> null
        }
        val primary = steamEntry(empty = true)
        val other = if (localUnsupported) {
            LunetStyle.icon(activity, R.drawable.ic_info, HomeUiText.whyUnavailable, ::showLocalUnavailable)
        } else {
            LunetStyle.icon(activity, R.drawable.ic_display, HomeUiText.streamTitle) { selectTab(SystemTab.Stream) }
        }
        welcomePage(activity, page, addGameIntro, notice, controls.row(primary, other)) { kind ->
            val filter = when (kind) {
                TitleSource.Local -> LibraryFilter.Local
                TitleSource.Epic -> LibraryFilter.Epic
                TitleSource.Gog -> LibraryFilter.Gog
            }
            selectTab(SystemTab.Home, filter)
            importTitles(kind)
        }
        entryDefault = primary
    }

    private val libraryWidth get() = content.width.takeIf { it > 0 } ?: resources.displayMetrics.widthPixels

    private fun libraryGrid(toolbar: Boolean) = HomeGrid(activity, libraryWidth, browser.catalog.layout,
        if (toolbar) content.height - dp(78) else 0)

    private fun pinLibraryActions(page: LinearLayout, row: View, fullWidth: Boolean = true) {
        val params = FrameLayout.LayoutParams(if (fullWidth) -1 else -2, dp(LunetStyle.TOOL_DP))
        params.topMargin = dp(6)
        content.addView(row, params)
        ((page.parent as ScrollView).layoutParams as FrameLayout.LayoutParams).topMargin = params.topMargin + params.height
    }

    private fun renderLibrary(filter: LibraryFilter) {
        val store = tab.storeLibrary != null
        val cards = when (tab) {
            SystemTab.Steam -> steamGames.map(HomeWall::steamCard)
            SystemTab.Epic -> epicCards()
            else -> wallCards()
        }
        val catalog = browser.catalog
        val items = catalog.items(cards, filter)
        val filtered = browser.filtering
        val sourceEmpty = cards.none { filter.source == null || it.source == filter.source }
        val runtime = when (filter) {
            LibraryFilter.Arcade -> null
            LibraryFilter.Epic -> GameRuntime.EpicClient
            LibraryFilter.Gog, LibraryFilter.Local -> GameRuntime.Local
            LibraryFilter.Steam -> GameRuntime.SteamClient
            LibraryFilter.All -> if (steamGames.isEmpty()) GameRuntime.Local else GameRuntime.SteamClient
        }
        val components: (() -> Unit)? = if (runtime != null && desktopKind != HomeUiFormat.DesktopKind.Checking &&
            desktopKind != HomeUiFormat.DesktopKind.Unsupported && gameSetup?.plan(runtime) != SetupPlan.Ready)
            ({ ComponentSetupFlow.prepareGame(activity, runtime) { refreshDesktopStatus() } }) else null
        if (!store) pageHeader.addView(browser.header(filter, items.size, libraryWidth, { backToWall() },
            { selectTab(SystemTab.Home, it) }, components))
        val page = content.addScrollPage()
        val scroll = page.parent as ScrollView
        if (store && sessionLive()) addResumeButton(page)
        fun addActions(actions: View) {
            if (store || filtered) {
                val row = if (store) browser.storeHeader(filter, actions, items.size, components) else actions
                pinLibraryActions(page, row, fullWidth = store)
            } else page.addView(actions, RowParams(-1, -2).apply { topMargin = dp(8) })
        }
        if (browser.scrollY > 0) scroll.post {
            if (scroll.isShown) scroll.scrollTo(0, browser.scrollY)
        }
        scroll.setOnScrollChangeListener { _, _, y, _, _ -> if (scroll.isShown) browser.scrollY = y }
        hint.hint = uiText(R.string.library_select_hint, libraryCycleLabel)
        if (filtered) {
            val description = listOfNotNull(uiText(R.string.library_favorite).takeIf { catalog.onlyFavorites },
                catalog.query.takeIf { it.isNotBlank() }?.let { "“$it”" }).joinToString(" · ")
            val clear = LunetStyle.button(activity, uiText(R.string.library_filter_summary, description, items.size)) { browser.clearFilters() }.apply {
                tag = "library-clear"
                contentDescription = uiText(R.string.library_clear_filter, text)
                LunetStyle.pageAction(this, R.drawable.ic_close, primary = false)
            }
            addActions(clear)
            if (items.isEmpty()) {
                firstLibraryTile = clear
                page.addView(noteLine(if (catalog.query.isBlank()) uiText(R.string.library_no_favorites)
                    else uiText(R.string.library_no_results), LunetStyle.secondary), noteParams())
            }
        }
        if (!filtered) when (filter) {
            LibraryFilter.All -> if (sourceEmpty) renderAddGames(page)
            LibraryFilter.Steam -> {
                val entry = steamEntry(empty = sourceEmpty)
                val transfer = if (store) downloads.button(readOnly = localUnsupported) else null
                val rescan = controls.rescan("steam", scanningSteam) { reloadSteam(manual = true) }
                val help = if (sourceEmpty && !localUnsupported) {
                    LunetStyle.icon(activity, R.drawable.ic_info, HomeUiText.gettingStartedTitle, ::showSteamGuide)
                        .apply { tag = "steam-help" }
                } else null
                val actions = controls.row(entry, transfer, rescan, help)
                if (sourceEmpty) {
                    entryDefault = entry
                    val body = when {
                        steamAction == HomeUiFormat.SteamAction.InstallDriver -> uiText(R.string.home_driver_intro)
                        localUnsupported -> unsupportedExplain().body
                        !steamLoaded -> HomeUiText.titleScanning
                        else -> HomeUiText.steamEmptyBody
                    }
                    page.addStoreIntro(HomeUiText.steamLibrary, body, actions)
                } else addActions(actions)
            }
            LibraryFilter.Local -> renderTitles(TitleSource.Local, page, ::addActions)
            LibraryFilter.Epic -> renderTitles(TitleSource.Epic, page, ::addActions)
            LibraryFilter.Gog -> renderTitles(TitleSource.Gog, page, ::addActions)
            LibraryFilter.Arcade -> if (sourceEmpty) {
                val add = LunetStyle.pageAction(activity, R.drawable.ic_folder, uiText(R.string.library_open_arcade)) { selectTab(SystemTab.Arcade) }
                firstLibraryTile = add
                page.addView(homeInfoBand(activity, uiText(R.string.library_arcade_empty), null,
                    activity.getString(R.string.arcade_library_empty), controls.row(add)), shelfParams())
            }
        }
        if (items.isEmpty()) return
        val mixed = items.any { it.source != items.first().source }
        val grid = libraryGrid(store || filtered)
        // The account cache can contain thousands of games. Search and sort the whole library,
        // then create views only for the page containing the selected game.
        val pageSize = 48
        val paged = tab == SystemTab.Epic && items.size > pageSize
        val first = if (paged) items.indexOfFirst { it.key == browser.selectedKey }.coerceAtLeast(0) / pageSize * pageSize else 0
        val visible = if (paged) items.subList(first, minOf(first + pageSize, items.size)) else items
        visible.forEachIndexed { index, card ->
            val tile = HomeTile(activity, card, grid.list, card.key in catalog.favorites,
                mixed, load = artwork::loadLibraryArt, onClick = { openDetails(card) },
                onFocused = {
                    browser.selectedKey = card.key
                    val label = if (card.key in catalog.favorites) uiText(R.string.library_unfavorite) else uiText(R.string.library_favorite)
                    hint.hint = uiText(R.string.library_grid_hint, label, libraryCycleLabel)
                }).apply { tag = "library-item-$index" }
            if (firstLibraryTile == null || card.key == browser.selectedKey) firstLibraryTile = tile
            grid.add(tile)
        }
        page.addView(grid, RowParams(-1, -2).apply { topMargin = dp(12) })
        if (paged) {
            fun jump(offset: Int) {
                browser.selectedKey = items[offset].key
                browser.scrollY = 0
                refreshPage()
            }
            page.addView(LinearLayout(activity).apply {
                gravity = Gravity.CENTER
                fun step(icon: Int, label: String, offset: Int) {
                    addView(LunetStyle.icon(activity, icon, label) { jump(offset) }.apply {
                        isEnabled = offset in items.indices
                        if (!isEnabled) alpha = LunetStyle.disabledAlpha
                    }, RowParams(dp(LunetStyle.TOOL_DP), dp(LunetStyle.TOOL_DP)))
                }
                step(R.drawable.ic_back, uiText(R.string.library_previous_page), first - pageSize)
                addView(LunetStyle.text(activity, uiText(R.string.library_page, first / pageSize + 1, items.lastIndex / pageSize + 1),
                    14f, LunetStyle.secondary), RowParams(-2, -2).apply { marginStart = dp(14); marginEnd = dp(14) })
                step(R.drawable.ic_arrow, uiText(R.string.library_next_page), first + pageSize)
            }, RowParams(-1, -2).apply { topMargin = dp(12) })
        }
    }

    private fun prepareBundledDesktop() {
        if (tab == SystemTab.Linux && !busy && DesktopInstallModel.autoInstall(desktopInstall.state()) && !sessionLive()) {
            desktopInstall.start()
        }
    }

    private fun renderDesktop() {
        val page = content.addScrollPage()
        if (sessionLive()) addResumeButton(page)
        page.gravity = Gravity.CENTER_VERTICAL
        val entry = SystemTabEntries.linux(desktopInstall.state(), totalMemoryBytes())
        val panel = entryPanel(activity, entry, controls, desktopArt, ::onEntryAction)
        page.addView(panel.view, RowParams(-1, -2))
        entryDefault = panel.button
    }

    private fun onEntryAction(action: EntryAction) {
        when (action) {
            EntryAction.ConfigureDesktop -> {
                val imported = {
                    DesktopInstaller.refresh(activity)
                    selectTab(SystemTab.Linux)
                }
                if (DefaultSetupSource.autoPreviewAvailable(activity)) {
                    ComponentSetupImportFragment.offerDefault(activity, GuestSessionType.DESKTOP, onImported = imported)
                } else ComponentSetupImportFragment.pick(activity, GuestSessionType.DESKTOP, onImported = imported)
            }
            EntryAction.InstallDesktop, EntryAction.RetryInstall -> desktopInstall.start()
            EntryAction.CancelInstall -> desktopInstall.cancel()
            EntryAction.EnterDesktop -> {
                if (busy) return
                val start: () -> Unit = {
                    sessions.launch(GuestSessionType.DESKTOP, recordLaunch = false)
                }
                withSpaceCheck { if (sessionLive()) confirmSwitch(start) else start() }
            }
            EntryAction.OpenStream -> selectTab(SystemTab.Stream)
        }
    }

    private fun totalMemoryBytes(): Long = runCatching {
        val info = ActivityManager.MemoryInfo()
        activity.getSystemService(ActivityManager::class.java)?.getMemoryInfo(info)
        info.totalMem
    }.getOrDefault(0L)

    /** Steam tab 「进入 Steam 大屏」: the Steam client, no game (same readiness / switch / setup rules). */
    private fun enterSteamBigPicture() = startSteam(null, direct = false)

    /** Keep source-specific imports and scan diagnostics alongside the common game grid. */
    private fun renderTitles(kind: TitleSource, page: LinearLayout, addActions: (View) -> Unit) {
        val scan = titleScans[kind]
        if (scan == null && kind !in titleScanning) post { scanTitles(kind) }
        val rows = scan?.rows.orEmpty()
        val title = when (kind) {
            TitleSource.Local -> HomeUiText.localTitle
            TitleSource.Epic -> HomeUiText.epicTitle
            TitleSource.Gog -> HomeUiText.gogTitle
        }
        val importLabel = HomeImport.importButton(kind, null, null, false).text
        val help = LunetStyle.icon(activity, R.drawable.ic_info, uiText(R.string.library_import_help)) {
            showImportHelp(kind, importLabel)
        }.apply { tag = "${kind.id}-import-help" }
        val empty = rows.isEmpty()
        val epicTab = kind == TitleSource.Epic && tab == SystemTab.Epic
        val scanning = kind in titleScanning
        val rescan = controls.rescan(kind.id, scanning) { scanTitles(kind) }
        val add = LunetStyle.pageAction(activity, R.drawable.ic_folder, importLabel, showLabel = empty && !epicTab) {
            importTitles(kind)
        }
        add.tag = "${kind.id}-import"
        val state = scan?.epic
        val store = if (epicTab) {
            val label = when {
                localUnsupported || state == null -> uiText(R.string.library_epic)
                !state.installed -> uiText(R.string.library_install_epic)
                state.pending > 0 -> uiText(R.string.library_epic_pending, state.pending)
                else -> uiText(R.string.library_epic_accounts)
            }
            val icon = if (localUnsupported || state == null) R.drawable.ic_collection else R.drawable.ic_download
            val open = { epicStore.show(titleScans[kind], if (localUnsupported) ::showLocalUnavailable else null) }
            LunetStyle.pageAction(activity, icon, label, showLabel = empty, action = open).apply {
                tag = "epic-store"
                isSelected = !empty && !localUnsupported && (state?.pending ?: 0) > 0
            }
        } else null
        val actions = controls.row(store, add, rescan, help)
        entryDefault = store ?: add
        val imports = LibraryImportControls(activity, kind, add, controls) {
            HomeImportJobs.requestCancel(HomeUiText.importCancelling)
        }
        importControls = imports
        bindImportControls()
        val eyebrow = if (scan == null || scanning) HomeUiText.titleScanning else null
        if (empty) {
            if (epicTab) {
                val intro = when {
                    localUnsupported -> uiText(R.string.library_epic_unsupported)
                    state?.installed == true -> uiText(R.string.library_epic_installed)
                    else -> uiText(R.string.library_epic_setup)
                }
                page.addStoreIntro(uiText(R.string.library_epic_games), intro, actions)
            } else page.addView(homeInfoBand(activity, title, eyebrow, importInstructions(kind), actions), shelfParams())
        } else addActions(actions)
        page.addView(imports.status, noteParams())
        if (epicTab) {
            if (empty || state?.accounts?.isNotEmpty() == true && state.selected == null) {
                state?.summary?.let { page.addView(noteLine(it, LunetStyle.secondary), noteParams()) }
            }
            if (state != null && state.invalid > 0) {
                page.addView(noteLine(uiText(R.string.library_invalid_epic, state.invalid), LunetStyle.warning), noteParams())
            }
        }
        scan?.failure?.let { failure ->
            val details = LunetStyle.button(activity, uiText(R.string.library_scan_incomplete)) {
                LunetSheet(activity, uiText(R.string.library_scan_incomplete_title))
                    .text(uiText(R.string.library_scan_help))
                    .action(HomeUiText.titleRescan) { scanTitles(kind) }
                    .errorDetails(failure)
                    .show()
            }.apply {
                tag = "${kind.id}-scan-failure"
                LunetStyle.pageAction(this, R.drawable.ic_info, primary = false)
                setTextColor(LunetStyle.warning)
            }
            page.addView(details, RowParams(-2, -2).apply { topMargin = dp(6) })
        }
        if (kind == TitleSource.Epic && scan != null && scan.invalid.isNotEmpty()) {
            page.addView(noteLine(HomeUiFormat.epicInvalid(scan.invalid.size), LunetStyle.warning), noteParams())
        }
        // An external copy hidden by the same game in the internal library ([TitleShadowing]).
        HomeTitles.shadowNote(scan)?.let { page.addView(noteLine(it, LunetStyle.warning), noteParams()) }
        if (kind == TitleSource.Local && previousFileCount > 0) {
            page.addView(homeInfoBand(activity, HomeUiText.legacyFoldersTitle, HomeUiFormat.localFound(previousFileCount),
                HomeUiText.legacyFoldersBody), shelfParams())
        }
    }

    private fun importInstructions(kind: TitleSource) = when (kind) {
        TitleSource.Local -> HomeUiText.localDirBody
        TitleSource.Epic -> HomeUiText.epicDirBody
        TitleSource.Gog -> HomeUiText.gogDirBody
    }

    private fun showImportHelp(kind: TitleSource, label: String) {
        val sheet = LunetSheet(activity, label, compact = true)
            .text(importInstructions(kind))
            .action(uiText(R.string.library_select_folder), enabled = HomeImportJobs.running == null, icon = R.drawable.ic_folder) { importTitles(kind) }
        val dirs = TitleLibraryLocations.candidates(kind, activity.filesDir, activity.getExternalFilesDir(null))
        HomeTitles.shownDir(dirs)?.let { dir ->
            sheet.action(uiText(R.string.library_manual_copy), icon = R.drawable.ic_copy, dismissBeforeAction = false) {
                val copy = if (kind == TitleSource.Epic) {
                    uiText(R.string.library_copy_epic)
                } else {
                    uiText(R.string.library_copy_local)
                }
                sheet.showChild(LunetSheet(activity, uiText(R.string.library_manual_copy)).text(copy).section(uiText(R.string.library_folder)).text(dir.absolutePath))
            }
        }
        sheet.show()
    }

    private fun noteLine(text: String, color: Int): View =
        LunetStyle.text(activity, text, 13f, color).apply { setPadding(dp(4), 0, dp(4), 0) }

    private fun noteParams() = RowParams(-1, -2).apply { topMargin = dp(8) }

    private fun scanAllTitles() {
        // All libraries share the same loading state on the wall.
        var refresh = false
        for (kind in TitleSource.entries) {
            if (queueScan(kind) && showsTitles(kind)) refresh = true
        }
        if (refresh) refreshPage()
    }

    private fun scanTitles(kind: TitleSource) {
        if (queueScan(kind)) refreshTitles(kind)
    }

    private fun queueScan(kind: TitleSource): Boolean {
        if (!titleScanning.add(kind)) return false
        ComponentManager.submit({ HomeTitles.scan(activity, kind) }) { result ->
            main.post {
                titleScanning -= kind
                showTitleScan(kind, result.map(titleActions::edited).getOrElse {
                    TitleScan(emptyList(), emptyList(), it.message ?: it.javaClass.simpleName)
                })
            }
        }
        return true
    }

    internal fun showTitleScan(kind: TitleSource, scan: TitleScan) {
        titleScans[kind] = scan
        refreshTitles(kind)
    }

    private fun refreshTitles(kind: TitleSource) {
        if (showsTitles(kind)) refreshPage()
    }

    private fun showsTitles(kind: TitleSource): Boolean = when (activeLibrary) {
        null -> tab == SystemTab.Home
        LibraryFilter.All -> true
        LibraryFilter.Local -> kind == TitleSource.Local
        LibraryFilter.Epic -> kind == TitleSource.Epic
        LibraryFilter.Gog -> kind == TitleSource.Gog
        LibraryFilter.Steam, LibraryFilter.Arcade -> false
    }

    private fun bindImportControls() {
        HomeImportJobs.run { importControls?.update(running, text, cancelling) }
    }

    private fun sweepImportLeftovers() {
        HomeImportSweep.start(activity.applicationContext, main) { note ->
            titleScans.clear()
            scanAllTitles()
            leftoverNote.text = note
            leftoverNote.visibility = VISIBLE
            leftoverNote.postDelayed({ leftoverNote.visibility = GONE }, LEFTOVER_NOTE_MS)
        }
    }

    private fun bindImportNotice() {
        // A filtered grid or game page has no inline import controls. Keep the task reachable.
        val page = if (detailKey != null || activeLibrary != null && browser.filtering) HomeSource.Steam else source
        val notice = HomeImportJobs.run { HomeImport.notice(page, running, text, cancelling) }
        importNoticeTarget = notice?.target
        if (notice == null) {
            if (importNotice.visibility == GONE) return
            val hadFocus = importNotice.hasFocus()
            val exit = if (hadFocus) noticeExitView() else null
            importNotice.visibility = GONE
            noticeReturn = null
            if (hadFocus) exit?.requestFocus()
            return
        }
        importNoticeTitle.text = notice.title
        importNoticeDetail.text = notice.detail
        importNoticeButton.contentDescription = listOf(notice.title, notice.detail, HomeUiText.importNoticeOpen)
            .joinToString(uiText(R.string.list_separator))
        importNotice.visibility = VISIBLE
    }

    /** The strip's 「查看导入」: open the importing page; focus 「取消导入」 (or the progress while cancelling). */
    private fun openImportPage(target: HomeSource) {
        if (browser.filtering) browser.enter(browser.selectedKey)
        selectSource(target)
        post {
            importControls?.takeIf { it.kind == target.titleSource() }?.focusTarget()?.requestFocus()
        }
    }

    private fun importTitles(kind: TitleSource) {
        val target = HomeImportJobs.run { HomeImport.importButton(kind, running, text, cancelling).opens }
        if (target == null) importFlow.pick(kind) else openImportPage(target)
    }

    private fun finishImport(report: ImportReport) {
        val kind = report.source
        report.scan?.let { titleScans[kind] = titleActions.edited(it) }
        bindImportControls()
        bindImportNotice()
        refreshTitles(kind)
        if (isAttachedToWindow) importFlow.present(report)
    }

    private fun HomeSource.titleSource(): TitleSource? = when (this) {
        HomeSource.Local -> TitleSource.Local
        HomeSource.Epic -> TitleSource.Epic
        HomeSource.Gog -> TitleSource.Gog
        else -> null
    }

    private fun notice(title: String, body: String) {
        LunetSheet(activity, title).text(body).show()
    }

    /** Rescan shortcuts before launch. A missing game must never resolve to a different title. */
    internal fun openTitleShortcut(target: GameShortcuts.Target) {
        if (sessionLive()) return notice(HomeUiText.shortcutBlockedTitle, GameShortcuts.SESSION_LIVE)
        ComponentManager.submit({ HomeTitles.scan(activity, target.source) }) { result ->
            main.post {
                if (activity.isFinishing || activity.isDestroyed) return@post
                val scan = result.getOrNull()
                if (scan != null) {
                    showTitleScan(target.source, titleActions.edited(scan))
                }
                val row = scan?.let { GameShortcuts.find(target, it.rows) }
                when {
                    scan == null -> notice(HomeUiText.shortcutBlockedTitle, HomeUiText.shortcutScanFailed)
                    row == null -> notice(HomeUiText.shortcutMissingTitle, "${target.title}\n${HomeUiText.shortcutMissing}")
                    sessionLive() -> notice(HomeUiText.shortcutBlockedTitle, GameShortcuts.SESSION_LIVE)
                    desktopKind == HomeUiFormat.DesktopKind.Checking -> homeLaunch.awaitCheck { openTitleShortcut(target) }
                    else -> launchTitle(row)
                }
            }
        }
    }

    /**
     * Starts [row] directly (`DirectTitle`, d3d11 session, no launcher). Missing components go
     * through the first-run setup for that session type, then the same title starts.
     */
    private fun launchTitle(row: TitleRow, epic: EpicClientAction? = null) {
        if (localUnsupported && row.source == TitleSource.Epic) return showLocalUnavailable()
        if (epic == null && row.epic?.imported == false) {
            epicStore.game(row, primary = true)
            return
        }
        if (epic == null && row.epicAction == EpicGameAction.Launcher) {
            EpicClientSheet.show(activity, row) { action -> launchTitle(row, action) }
            return
        }
        if (desktopKind == HomeUiFormat.DesktopKind.Checking) {
            homeLaunch.awaitCheck { launchTitle(row, epic) }
            return
        }
        artwork.prefetch.launch()
        // Native would refuse a hidden copy (`title_shadowed`); say so before starting a session.
        if (HomeTitles.hiddenBy(row.directTitle(), titleScans[row.source]) != null) {
            titleActions.showBlocked(row.copy(launchable = false, error = TitleShadowing.LAUNCH_ERROR))
            return
        }
        if (epic == null && !HomeTitles.canLaunch(row)) {
            titleActions.showBlocked(row)
            return
        }
        val playing = epic == null || epic is EpicClientAction.Launch
        if (epic is EpicClientAction.Launch && epic.mirror == null &&
            SaveSyncStorage.enabled(activity, row.directTitle().settingsKey())) {
            LunetSheet(activity, uiText(R.string.library_save_choice))
                .text(uiText(R.string.library_save_conflict))
                .action(uiText(R.string.library_epic_only), description = uiText(R.string.library_epic_only_hint)) {
                    launchTitle(row, EpicClientAction.Launch(epic.info, mirror = false))
                }
                .action(uiText(R.string.library_lunet_sync), description = uiText(R.string.library_lunet_sync_hint)) {
                    launchTitle(row, EpicClientAction.Launch(epic.info, mirror = true))
                }
                .action(uiText(R.string.action_cancel)) {}.show()
            return
        }
        val start: () -> Unit = {
            val mirror = playing && (epic as? EpicClientAction.Launch)?.mirror != false
            SaveSyncSheet.beforeLaunch(activity, null, row.directTitle().takeIf { playing }, mirror) {
                EpicClientAction.prepare(activity, row.directTitle(), epic) { prepared ->
                    homeLaunch.dispatch {
                        sessions.launchTitle(row, prepared).also { launched ->
                            if (launched && playing) titleRecent.record(row)
                            if (launched && prepared != null) epicRefreshOnReturn = true
                        }
                    }
                }
            }
        }
        launchWithRuntime(if (epic != null) GameRuntime.EpicClient else GameRuntime.Local, start)
    }

    // Check space before setup or a switch, so cancelling cannot interrupt the current game.
    private fun withSpaceCheck(launch: () -> Unit) = LaunchSpaceGuard.confirm(activity, launch)

    private fun launchWithRuntime(runtime: GameRuntime, start: () -> Unit) {
        if (desktopKind == HomeUiFormat.DesktopKind.Unsupported) return showLocalUnavailable()
        val launch = { if (sessionLive()) confirmSwitch(start) else start() }
        withSpaceCheck {
            if (gameSetup?.plan(runtime) == SetupPlan.Ready) {
                launch()
            } else ComponentSetupFlow.prepareGame(activity, runtime) {
                if (!isAttachedToWindow || activity.isFinishing || activity.isDestroyed) return@prepareGame
                // A newly installed driver must pass the real probe before starting the selected title.
                homeLaunch.awaitCheck {
                    if (desktopKind == HomeUiFormat.DesktopKind.Unsupported) showLocalUnavailable()
                    else if (gameSetup?.plan(runtime) == SetupPlan.Ready) launch()
                    else LunetSheet(activity, ComponentSetupText.failedTitle).text(ComponentSetupText.stillIncomplete)
                        .action(ComponentSetupText.retry) { launchWithRuntime(runtime, start) }.show()
                }
                refreshDesktopStatus()
            }
        }
    }

    private fun shelfParams() = RowParams(-1, -2).apply { topMargin = dp(14) }

    private fun LinearLayout.addStoreIntro(title: String, body: String, actions: View) {
        gravity = Gravity.CENTER_VERTICAL
        addView(homeIntro(homeIntroCopy(activity, title, body, actions), libraryArt))
    }

    private fun showSteamGuide() {
        LunetSheet(activity, HomeUiText.gettingStartedTitle, compact = true)
            .section(HomeUiText.steamStep1)
            .text(HomeUiFormat.status(desktopKind))
            .section(HomeUiText.steamLibrary)
            .text(HomeUiText.steamStep2)
            .text(HomeUiText.steamStep3)
            .show()
    }

    private fun addReturnBand(page: LinearLayout): Boolean {
        if (sessionLive()) {
            addResumeButton(page)
            return true
        }
        val directory = activity.noBackupFilesDir
        val saved = try {
            SuspendedGame.read(directory)
        } catch (e: java.io.IOException) {
            android.util.Log.w("LunetHome", "Could not read suspended game", e)
            null
        } ?: return false
        val steam = if (saved.source == "steam")
            saved.findSteam(steamGames, GuestRuntimeFiles.defaultSteamDir(activity)) else null
        val row = TitleSource.fromId(saved.source)?.let { saved.findTitle(titleScans[it]?.rows.orEmpty()) }
        val name = steam?.title ?: row?.title ?: return false
        val reopen = LunetStyle.button(activity, uiText(R.string.library_reopen, name)) {
            LunetSheet(activity, name)
                .text(uiText(R.string.library_reopen_hint))
                .action(uiText(R.string.library_reopen_action)) {
                    if (steam != null) startSteam(steam, saved.direct) else row?.let(::launchTitle)
                }
                .also { sheet ->
                    val title = row?.directTitle()
                    val key = steam?.appId ?: title?.settingsKey() ?: return@also
                    val id = TransferTitle.of(key, title) ?: return@also
                    GameCheckpointSheet.management(sheet, activity, key, id, resume = true)
                }
                .action(uiText(R.string.library_remove_record)) {
                    try {
                        saved.forget(directory)
                        refreshPage()
                    } catch (e: java.io.IOException) {
                        LunetSheet(activity, uiText(R.string.library_remove_failed)).text(uiText(R.string.library_check_storage)).show()
                    }
                }
                .show()
        }.apply {
            LunetStyle.pageAction(this, R.drawable.ic_play, primary = false)
            tooltipText = text
        }
        page.addView(reopen, RowParams(-2, dp(LunetStyle.TOOL_DP)))
        return true
    }

    private fun addResumeButton(page: LinearLayout) {
        val resume = LunetStyle.pageAction(activity, R.drawable.ic_play, HomeUiText.resumeSession, action = sessions::resume)
        resume.tag = "resume-session"
        page.addView(resume, RowParams(-2, dp(LunetStyle.TOOL_DP)))
    }

    /** Read storage roots and manifests on the component worker, never on the navigation thread. */
    internal fun reloadSteam(manual: Boolean = false) {
        if (scanningSteam) return
        scanningSteam = true
        if (manual) refreshPage()
        ComponentManager.submit({
            val dirs = TitleLibraryLocations.existing(
                TitleLibraryLocations.steam(activity.filesDir, activity.getExternalFilesDir(null)),
            )
            val clients = dirs.associateWith { ComponentManager.steamLibrary(activity, it) }
            val games = HomeTitles.mergeSteam(clients.values.flatMap { it.games })
            Triple(games, clients, GuestRuntimeFiles.defaultSteamDir(activity))
        }) { result ->
            main.post {
                scanningSteam = false
                if (activity.isFinishing || activity.isDestroyed) return@post
                result.onFailure {
                    android.util.Log.w("SteamLibrary", "Library refresh failed", it)
                    if (manual) notice(uiText(R.string.library_steam_refresh_failed), uiText(R.string.library_rescan_hint))
                }
                result.onSuccess { (_, clients, primary) ->
                    if (manual && clients.values.any { it.recentUnavailable }) {
                        notice(uiText(R.string.library_recent_failed), uiText(R.string.library_recent_hint))
                    }
                    downloads.clients = clients
                    downloads.primary = primary
                }
                val games = result.getOrNull()?.first ?: steamGames
                if (steamLoaded && games == steamGames && !manual && activeLibrary != LibraryFilter.Steam) return@post
                steamGames = games
                artwork.covers.bindLibrary(games)
                steamLoaded = true
                if (tab == SystemTab.Steam || (tab == SystemTab.Home && (library == null || library == LibraryFilter.All || library == LibraryFilter.Steam))) {
                    refreshPage()
                }
            }
        }
    }

    internal fun showSteamGames(games: List<SteamGame>) {
        steamGames = games
        steamLoaded = true
        selectTab(SystemTab.Home)
    }

    /** Refresh runtime actions in every PC library, keeping the home selection in place. */
    private fun bindDesktop() {
        if (detailKey != null) renderSource()
        else if (tab == SystemTab.Home && library == null && wallHeroShown) {
            if (wallRail?.browsing == true) bindHeroButtons(selectedCard()) else selectedCard()?.let(::bindWallHero)
        } else if (activeLibrary != LibraryFilter.Arcade && (tab == SystemTab.Home || activeLibrary != null)) {
            renderSource()
        }
        applyFocusPolicy()
    }

    private fun unsupportedExplain() = HomeUiFormat.unsupportedExplain(lastDesktopProbe, streamTab.hasSelection)

    private fun showLocalUnavailable() {
        val explain = unsupportedExplain()
        val sheet = LunetSheet(activity, HomeUiText.unsupportedTitle, compact = true).text(explain.body)
        if (lastDesktopProbe?.routeFailed != false) {
            sheet.action(uiText(R.string.library_recheck), icon = R.drawable.ic_rescan) { refreshDesktopStatus() }
        }
        sheet.action(HomeUiText.streamTitle, icon = R.drawable.ic_display) { selectTab(SystemTab.Stream) }
            .action(explain.action, icon = R.drawable.ic_info) { streamTab.showGuide() }
            .show()
    }

    internal fun refreshDesktopStatus() {
        val generation = ++statusGeneration
        desktopKind = HomeUiFormat.DesktopKind.Checking
        bindDesktop()
        Thread({
            val status = runCatching {
                ComponentManager.recover(activity)
                val snapshot = ComponentManager.status(activity)
                val profiles = snapshot.optJSONObject("profiles")
                HomeReadiness.readyTypes { profiles?.optString(it) } to GameRuntimeSetup.read(snapshot)
            }.onFailure { android.util.Log.w("LunetHome", "Could not read game runtime status", it) }.getOrNull()
            val readyTypes = status?.first.orEmpty()
            val probe = GpuCapabilityProbe.runAndLog(
                activity,
                // The library checks local play. A paired PC must not hide component setup.
                streamAvailable = false,
                localReady = GuestSessionType.STEAM in readyTypes || HomeReadiness.canStartTitles(readyTypes),
                devTier = DevComponentConfig.devTier(activity),
            )
            post {
                if (generation != statusGeneration || !isAttachedToWindow || activity.isFinishing || activity.isDestroyed) return@post
                gameSetup = status?.second
                val checked = if (status == null) probe.copy(routeFailed = true) else probe
                lastDesktopProbe = checked
                desktopKind = HomeUiFormat.classify(checked, steamReady = GuestSessionType.STEAM in readyTypes,
                    needsDriver = gameSetup?.needsDriver == true)
                bindDesktop()
                reloadSteam()
                homeLaunch.checkFinished()
            }
        }, "lunet-home-status").start()
    }

    /**
     * Starts Steam [game] (null: the Steam client alone). [direct] (needs a game) runs its own executable under Wine
     * with the Steamworks bridge as needed. Otherwise Steam opens it (`steam://rungameid`). Either
     * way the app id goes to `linuxGuestSpec(game = …)` so that game's settings apply.
     */
    private fun startSteam(game: SteamGame?, direct: Boolean, action: SteamClientAction? = null, clientDir: String? = null) {
        if (busy) return
        if (desktopKind == HomeUiFormat.DesktopKind.Checking) {
            homeLaunch.awaitCheck { startSteam(game, direct, action, clientDir) }
            return
        }
        if (game?.installed == false) {
            if (localUnsupported) return showLocalUnavailable()
            LunetSheet(activity, game.title).text(HomeUiText.titleInstallIncomplete)
                .action(HomeUiText.openSteamInstall) {
                    if (SteamClientAction.validAppId(game.appId)) {
                        startSteam(null, false, SteamClientAction.Install(game.appId), game.steamDir)
                    } else enterSteamBigPicture()
                }.show()
            return
        }
        artwork.prefetch.launch()
        val useDirect = direct && game != null
        val dispatch: (SteamProtonTool?) -> Unit = { setupTool ->
            SaveSyncSheet.beforeLaunch(activity, game?.appId) {
                homeLaunch.dispatch {
                    sessions.launch(
                        GuestSessionType.STEAM,
                        game?.appId,
                        title = game?.title,
                        direct = useDirect,
                        steamDir = game?.steamDir ?: clientDir,
                        steamAction = action,
                        setupTool = setupTool,
                        recordLaunch = action == null,
                    )
                }
            }
        }
        val start: () -> Unit = {
            if (!useDirect) SteamProton.launch(activity, game, clientDir, ::enterSteamBigPicture, dispatch)
            else dispatch(null)
        }
        if (action != null && desktopKind == HomeUiFormat.DesktopKind.Ready && sessionLive()) {
            busy = true
            SteamClientChannel.request(activity, action, clientDir) { result ->
                busy = false
                if (!isAttachedToWindow || activity.isFinishing || activity.isDestroyed) return@request
                when (result) {
                    SteamClientChannel.Result.Queued -> sessions.resume()
                    SteamClientChannel.Result.OtherSession -> withSpaceCheck {
                        if (sessionLive()) confirmSwitch(start) else start()
                    }
                    SteamClientChannel.Result.NotReady -> LunetSheet(activity, uiText(R.string.library_steam_busy))
                        .text(uiText(R.string.library_steam_busy_hint))
                        .action(HomeUiText.resumeSession) { sessions.resume() }.show()
                }
            }
            return
        }
        launchWithRuntime(if (useDirect) GameRuntime.SteamDirect else GameRuntime.SteamClient, start)
    }

    /**
     * One session at a time, and a running session does not yet take a new game from the app:
     * offer to go back to it, or to end it and [start] the chosen game fresh.
     */
    private fun confirmSwitch(start: () -> Unit) {
        LunetSheet(activity, HomeUiText.sessionRunningTitle)
            .text(HomeUiText.switchGameBody)
            .action(HomeUiText.resumeSession, icon = R.drawable.ic_play) { sessions.resume() }
            .action(HomeUiText.endAndStart, icon = R.drawable.ic_arcade_exit, destructive = true) {
                busy = true
                bindDesktop()
                Thread({
                    LinuxSessionService.stopLive()
                    post {
                        busy = false
                        bindDesktop()
                        start()
                    }
                }, "lunet-home-switch").start()
            }
            .show()
    }

    /** The unattended GPU probe prefers a ready Vulkan test or Steam session. */
    internal fun openLinuxSession(autoLaunch: Boolean = false) {
        val streamAvailable = streamTab.hasSelection
        Thread({
            val readyTypes = runCatching {
                ComponentManager.recover(activity)
                val profiles = ComponentManager.status(activity).optJSONObject("profiles")
                HomeReadiness.readyTypes { profiles?.optString(it) }
            }.getOrDefault(emptySet())
            val route = GpuCapabilityProbe.runAndLog(
                activity,
                streamAvailable = streamAvailable,
                localReady = readyTypes.isNotEmpty(),
                devTier = DevComponentConfig.devTier(activity),
            ).route
            val gpu = GpuCapabilityProbe.gpuName
            post {
                if (autoLaunch) {
                    val type = when {
                        GuestSessionType.VKCUBE in readyTypes -> GuestSessionType.VKCUBE
                        GuestSessionType.STEAM in readyTypes -> GuestSessionType.STEAM
                        else -> GuestSessionType.VKCUBE
                    }
                    android.util.Log.i("GpuCapabilityProbe", "App Probe autoLaunch type=${type.code} route=$route")
                    sessions.launch(type, recordLaunch = false)
                } else {
                    sessions.showRoutes(route, readyTypes, gpu)
                }
            }
        }, "lunet-linux-route").start()
    }

    fun render(grant: NearbyGrant?, busy: Boolean, message: String, controllerConnected: Boolean,
        notice: HomeNotice = HomeNotice.Hidden) {
        val hostChanged = streamTab.updateGrant(grant)
        val busyChanged = this.busy != busy
        this.busy = busy
        artwork.updatePrefetch()
        systemHeader.showController(controllerConnected)
        val failure = notice == HomeNotice.Failure
        status.text = when {
            busy -> message.substringBefore('\n').ifBlank { uiText(R.string.library_preparing) }
            failure -> message.substringBefore('\n')
            notice == HomeNotice.Disconnected -> uiText(R.string.main_disconnected)
            notice == HomeNotice.Paused -> uiText(R.string.library_paused)
            else -> ""
        }
        status.setTextColor(if (failure) LunetStyle.danger else LunetStyle.secondary)
        status.visibility = if (status.text.isEmpty()) GONE else VISIBLE
        val controllerChanged = focusPolicy.setGamepadConnected(controllerConnected || HomeFocusPolicy.connectedGamepadPresent())
        when {
            source == HomeSource.Stream && (hostChanged || busyChanged) -> refreshPage()
            busyChanged && detailKey != null -> refreshPage()
            busyChanged && wallHeroShown -> { bindHeroButtons(selectedCard()); applyFocusPolicy() }
            controllerChanged -> applyFocusPolicy()
        }
    }

    fun renderSavedHosts(hosts: List<SavedHost>, selectedId: String?, busy: Boolean) {
        val hostChanged = streamTab.updateHosts(hosts, selectedId)
        if (!hostChanged && this.busy == busy) return
        this.busy = busy
        artwork.updatePrefetch()
        when {
            source == HomeSource.Stream || detailKey != null -> refreshPage()
            wallHeroShown -> bindHeroButtons(selectedCard())
        }
    }

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        homeLaunch.attach()
        updateBackHandler()
        desktopInstallWatch?.close()
        desktopInstallWatch = desktopInstall.observe {
            prepareBundledDesktop()
            systemHeader.select(tab, desktopInstall.state() is DesktopInstallState.Installing)
            if (tab == SystemTab.Linux) refreshPage()
        }
        refreshDesktopStatus()
        HomeImportPicks.register(this) { pick -> post { importFlow.start(pick.source, pick.folder) } }
        HomeImportJobs.register(this, importListener)
        activity.registerActivityLifecycleCallbacks(lifecycleWatch)
        artwork.attach()
    }

    fun releaseArtwork() = artwork.close()

    override fun onDetachedFromWindow() {
        homeLaunch.detach()
        updateBackHandler(false)
        artwork.detach()
        if (tab == SystemTab.Linux) desktopInstall.pauseOnLeave()
        activity.unregisterActivityLifecycleCallbacks(lifecycleWatch)
        HomeImportPicks.unregister(this)
        HomeImportJobs.unregister(this)
        desktopInstallWatch?.close()
        desktopInstallWatch = null
        super.onDetachedFromWindow()
    }

    override fun onWindowFocusChanged(hasWindowFocus: Boolean) {
        super.onWindowFocusChanged(hasWindowFocus)
        // A sheet, the takeover or another activity took the window: trailer off, decoder released.
        if (!hasWindowFocus) return artwork.stop(HeroVideoStop.Pause)
        // Reattachment can miss the Activity resume callback; a genuine focus return repairs it.
        // Repeated focus gains without pause do NOT release an already-submitted launch.
        homeLaunch.resume()
        artwork.resumePrefetch()
        val back = HomeReturnFocus.consume()
        if (back == null) return artwork.resumeVideo()
        selectTab(back)
        val button = systemHeader.button(back)
        button.post { if (button.isShown) button.requestFocus() }
    }

    override fun onWindowVisibilityChanged(visibility: Int) {
        super.onWindowVisibilityChanged(visibility)
        if (visibility != VISIBLE) artwork.stop(HeroVideoStop.Pause)
        else if (isAttachedToWindow) artwork.updatePrefetch()
    }

    private companion object {
        const val LEFTOVER_NOTE_MS = 8_000L
    }
}
