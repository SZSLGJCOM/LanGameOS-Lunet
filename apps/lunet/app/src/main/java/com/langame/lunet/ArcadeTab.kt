package com.langame.lunet

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Intent
import android.content.res.ColorStateList
import android.net.Uri
import android.view.Gravity
import android.view.View
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.LinearLayout.LayoutParams as RowParams
import android.widget.ProgressBar
import java.io.File
import java.util.concurrent.Executors

/** The arcade page never opens a game without a separate tap or controller confirmation. */
internal class ArcadeTab(
    private val activity: Activity,
    private val tools: HomeActions,
    private val createGrid: () -> HomeGrid,
    private val launch: (ArcadeGame, ArcadeLan?) -> Unit,
    private val refresh: () -> Unit,
) {
    private val cabinetArt by lazy { activity.getDrawable(R.drawable.lunet_arcade) }
    private var games: List<ArcadeGame>? = null
    private var progress: Int? = null
    private val busy get() = progress != null
    private var loadId = 0
    private var report: ArcadeLibraryImport.Report? = null
    private var selectedId: String? = null
    private var failure: String? = null

    /** Shared with the home wall on the UI thread. Null until the first index read finishes. */
    internal val libraryGames: List<ArcadeGame>? get() = games

    fun ensureLoaded() {
        if (games == null && !busy) load(null)
    }

    fun rememberSelection(id: String) {
        selectedId = id
        if (report?.issues?.isEmpty() == true) report = null
    }

    /** The caller supplies the same scrolling page as the other home libraries. */
    fun render(page: LinearLayout, pinToolbar: (View) -> Unit): View? {
        ensureLoaded()
        return renderLibrary(page, games.orEmpty(), pinToolbar)
    }

    internal fun renderLibrary(page: LinearLayout, rows: List<ArcadeGame>, pinToolbar: (View) -> Unit): View? {
        val configuration = activity.resources.configuration
        val fontScale = configuration.fontScale.coerceAtLeast(1f)
        val width = configuration.screenWidthDp
        val narrow = width < 520 || width / fontScale < 394
        val empty = rows.isEmpty()
        val addLabel = text(R.string.arcade_library_import)
        val add = LunetStyle.pageAction(activity, R.drawable.ic_folder, addLabel, showLabel = empty, action = ::pick)
        add.tag = "arcade-import"
        add.isEnabled = !busy
        if (busy) add.alpha = LunetStyle.disabledAlpha
        val help = LunetStyle.icon(activity, R.drawable.ic_info, text(R.string.arcade_library_help), ::showHelp).apply {
            tag = "arcade-help"
        }
        if (empty) {
            page.setPadding(activity.dp(6), activity.dp(6), activity.dp(6), activity.dp(12))
            page.gravity = Gravity.CENTER_VERTICAL
            val intro = homeIntroCopy(activity, text(R.string.arcade_library_title),
                text(R.string.arcade_library_empty), tools.row(add, help))
            val art = ImageView(activity).apply {
                setImageDrawable(cabinetArt)
                importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
            }
            if (narrow) {
                page.addView(intro, row(0))
                page.addView(art, RowParams(-1, activity.dp(208)))
            } else {
                val height = (configuration.screenHeightDp - 114).coerceIn(182, 424)
                page.addView(LinearLayout(activity).apply {
                    gravity = Gravity.CENTER_VERTICAL
                    isBaselineAligned = false
                    addView(intro, RowParams(0, -2, 0.55f))
                    addView(art, RowParams(0, activity.dp(height), 0.45f))
                }, row(0))
            }
            val details = showImportStatus(intro)
            return if (busy) null else details ?: add
        }

        val multiplayer = rows.filter { it.supportsLan }
        val lan = if (multiplayer.isNotEmpty() && activity is MainActivity) {
            LunetStyle.icon(activity, R.drawable.ic_players, text(R.string.arcade_lan_title)) {
                activity.withLocalNetwork {
                    ArcadeLanSheet(activity, worker, launch).choose(multiplayer, selectedId)
                }
            }.apply {
                tag = "arcade-lan"
                isEnabled = !busy
                if (busy) alpha = LunetStyle.disabledAlpha
            }
        } else null
        pinToolbar(tools.libraryBar(tools.row(add, lan), rows.size).apply {
            addView(tools.row(help), RowParams(-2, -2))
        })
        val details = showImportStatus(page)
        val grid = createGrid()
        val titleCounts = rows.groupingBy { it.displayTitle }.eachCount()
        var first: HomeTile? = null
        var selected: HomeTile? = null
        for (game in rows) {
            val file = File(game.path).name
            val summary = activity.getString(R.string.arcade_library_description, game.board, game.players, game.buttons, file)
            val tile = HomeTile(activity, HomeWall.arcadeCard(game, 0), grid.list,
                subtitle = file.takeIf { titleCounts.getValue(game.displayTitle) > 1 },
                onClick = {
                    rememberSelection(game.id)
                    launch(game, null)
                }).apply {
                tag = "arcade-game-" + game.id
                tools.bind(this, text(R.string.arcade_library_start) + uiText(R.string.arcade_ui_cover_hint))
                contentDescription = activity.getString(R.string.arcade_library_play, game.displayTitle, summary)
                setOnLongClickListener {
                    coverMenu(game) {
                        if (isAttachedToWindow) reloadArcadeCover() else refresh()
                    }
                    true
                }
                isEnabled = !busy
                if (busy) alpha = LunetStyle.disabledAlpha
            }
            if (first == null) first = tile
            if (game.id == selectedId) selected = tile
            grid.add(tile)
        }
        page.addView(grid, row(12))
        if (busy) return null
        return if (report?.firstGameId != null && selected != null) selected else details ?: selected ?: first
    }

    private fun showImportStatus(parent: LinearLayout): View? {
        val message = progress?.let(::text) ?: failure ?: report?.summary
        if (!message.isNullOrEmpty()) {
            val color = when {
                failure != null -> LunetStyle.warning
                busy -> LunetStyle.secondary
                else -> LunetStyle.accent
            }
            val status = LinearLayout(activity).apply { gravity = Gravity.CENTER_VERTICAL }
            if (busy) status.addView(ProgressBar(activity).apply {
                indeterminateTintList = ColorStateList.valueOf(LunetStyle.accent)
                importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
            }, RowParams(activity.dp(18), activity.dp(18)).apply { marginEnd = activity.dp(8) })
            status.addView(LunetStyle.text(activity, message, 14f, color).apply {
                accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
            })
            parent.addView(status, row(10))
        }
        val issues = report?.issues.orEmpty()
        if (issues.isEmpty()) return null
        val details = LunetStyle.button(activity, activity.getString(R.string.arcade_library_issues, issues.size)) {
            LunetSheet(activity, text(R.string.arcade_library_problem_title))
                .text(issues.joinToString("\n\n"))
                .text(text(R.string.arcade_library_problem_hint))
                .show()
        }.apply {
            LunetStyle.pageAction(this, R.drawable.ic_info, primary = false)
            setTextColor(LunetStyle.warning)
            tag = "arcade-import-issues"
        }
        tools.bind(details, text(R.string.arcade_library_problem_title))
        parent.addView(details, RowParams(-2, -2).apply { topMargin = activity.dp(10) })
        return details
    }

    private fun showHelp() {
        LunetSheet(activity, text(R.string.arcade_library_help))
            .section(text(R.string.arcade_library_games))
            .text(text(R.string.arcade_library_games_hint))
            .section(uiText(R.string.library_cover))
            .text(uiText(R.string.arcade_ui_cover_help))
            .section(text(R.string.arcade_library_firmware))
            .text(text(R.string.arcade_library_firmware_hint))
            .text(text(R.string.arcade_library_qsound))
            .text(text(R.string.arcade_library_neogeo))
            .text(text(R.string.arcade_library_pgm))
            .show()
    }

    fun coverMenu(game: ArcadeGame, changed: () -> Unit) {
        val host = activity as? MainActivity ?: return
        fun active() = !host.isFinishing && !host.isDestroyed
        fun completed(ok: Boolean, message: String) {
            if (!active()) return
            if (ok) changed() else LunetSheet(host, uiText(R.string.arcade_ui_cover_unchanged), compact = true).text(message).show()
        }
        worker.execute {
            val custom = ArcadeCoverFile(host.filesDir, game).exists()
            host.runOnUiThread {
                if (!active()) return@runOnUiThread
                val sheet = LunetSheet(host, game.displayTitle, compact = true)
                if (!custom && game.poster == null) sheet.text(uiText(R.string.arcade_ui_cover_fallback))
                sheet.action(uiText(R.string.arcade_ui_cover_pick), icon = R.drawable.ic_cover) {
                    host.pickGameData(null, "image/*") { uri ->
                        ArcadePreviews.setCover(host, game, uri) { ok -> completed(ok, uiText(R.string.arcade_ui_cover_failed)) }
                    }
                }
                if (custom) {
                    sheet.action(uiText(R.string.arcade_ui_cover_auto), icon = R.drawable.ic_rescan) {
                        ArcadePreviews.setCover(host, game, null) { ok -> completed(ok, uiText(R.string.arcade_ui_cover_clear_failed)) }
                    }
                } else if (game.poster != null) {
                    sheet.action(uiText(R.string.arcade_ui_cover_fetch), icon = R.drawable.ic_rescan) {
                        ArcadePreviews.refresh(host, game.poster) { ok ->
                            completed(ok, uiText(R.string.arcade_ui_cover_network))
                        }
                    }
                }
                sheet.show()
            }
        }
    }

    @Suppress("DEPRECATION")
    private fun pick() {
        val picker = Intent(Intent.ACTION_OPEN_DOCUMENT)
            .addCategory(Intent.CATEGORY_OPENABLE)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            .setType("*/*")
            .putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
        try {
            activity.startActivityForResult(picker, PICK_MEDIA)
        } catch (_: ActivityNotFoundException) {
            failure = text(R.string.arcade_library_picker_error)
            refresh()
        }
    }

    fun importSelection(data: Intent?) {
        val selection = linkedSetOf<Uri>()
        data?.data?.let(selection::add)
        data?.clipData?.let { clip ->
            for (i in 0 until clip.itemCount) clip.getItemAt(i).uri?.let(selection::add)
        }
        load(selection.toList())
        refresh()
    }

    private fun load(selection: List<Uri>?) {
        val request = ++loadId
        progress = if (selection == null) R.string.arcade_library_loading else R.string.arcade_library_copying
        failure = null
        report = null
        val app = activity.applicationContext
        worker.execute {
            val result = selection?.let { ArcadeLibraryImport(app).run(it) }
            val listing = try {
                val indexed = ArcadeLibrary.list(app.filesDir)
                if (indexed.isEmpty()) indexed else {
                    val catalog = ArcadePosterCatalog.from(app)
                    indexed.map(catalog::describe).sortedWith(compareBy({ it.displayTitle }, { it.path }))
                }
            } catch (_: Exception) {
                null
            }
            activity.runOnUiThread {
                // A picker result can arrive while a recreated home is still reading its index.
                if (request != loadId || activity.isDestroyed || activity.isFinishing) return@runOnUiThread
                progress = null
                report = result
                selectedId = result?.firstGameId ?: selectedId
                if (listing == null) failure = text(R.string.arcade_library_load_error)
                games = listing ?: games.orEmpty()
                refresh()
            }
        }
    }

    private fun row(top: Int) = RowParams(-1, -2).apply { topMargin = activity.dp(top) }
    private fun text(resource: Int) = activity.getString(resource)

    companion object {
        const val PICK_MEDIA = 0x4152
        // A new home after Activity recreation sees the previous import before listing games.
        private val worker = Executors.newSingleThreadExecutor { Thread(it, "lunet-arcade-library") }
    }
}
