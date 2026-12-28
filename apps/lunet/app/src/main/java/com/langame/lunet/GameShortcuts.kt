package com.langame.lunet

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.pm.ShortcutInfo
import android.content.pm.ShortcutManager
import android.graphics.Bitmap
import android.graphics.drawable.Icon
import java.io.File

/**
 * 「添加到桌面」 for Local / Epic games: a pinned launcher shortcut that opens the invisible
 * [TitleShortcutActivity] with [ACTION] and the game's source / id / library folder. That activity
 * runs in its own task (so the launcher's task flags never touch the session's task), checks the
 * fields ([route]), and either refuses while a Linux session runs (bringing the session's task to
 * the front, [sessionTaskIndex]) or hands the game to [MainActivity] with [ACTION_FORWARD]. The
 * home then starts it through its own path (`LunetHomeView.launchTitle`: hidden copy,
 * launchability, space, setup); a game that is no longer in the library is reported, never
 * replaced by another one ([find]). Steam games are not offered here.
 *
 * Creating shortcuts is behind a developer switch ([enabled], off by default) until checked on a
 * device; shortcuts that already exist keep following these rules either way.
 * No permission is needed (`requestPinShortcut`); the launcher asks the player to confirm.
 */
internal object GameShortcuts {
    /** Launcher shortcut → [TitleShortcutActivity]. */
    const val ACTION = "com.langame.lunet.action.OPEN_TITLE_SHORTCUT"
    /** [TitleShortcutActivity] → [MainActivity], after the checks. */
    const val ACTION_FORWARD = "com.langame.lunet.action.START_TITLE_FROM_SHORTCUT"
    const val PREFS = "title-shortcut-enabled"
    private const val ENABLED_KEY = "enabled"
    const val EXTRA_SOURCE = "com.langame.lunet.extra.SHORTCUT_SOURCE"
    const val EXTRA_ID = "com.langame.lunet.extra.SHORTCUT_ID"
    const val EXTRA_DIR = "com.langame.lunet.extra.SHORTCUT_DIR"
    const val EXTRA_TITLE = "com.langame.lunet.extra.SHORTCUT_TITLE"

    /** What a shortcut names; [title] is only for messages. */
    data class Target(val source: TitleSource, val id: String, val libraryDir: String, val title: String)

    enum class Pin { Requested, Unsupported, Failed }

    /** What [TitleShortcutActivity] does with a launch. */
    enum class Route { Invalid, SessionLive, Forward }

    val SESSION_LIVE get() = HomeUiText.shortcutSessionLive
    val INVALID get() = HomeUiText.shortcutInvalid
    val LAB_SWITCH get() = HomeUiText.shortcutLabSwitch

    fun labDescription(on: Boolean): String = if (on) HomeUiText.shortcutLabOn else HomeUiText.shortcutLabOff

    fun route(target: Target?, sessionLive: Boolean): Route = when {
        target == null -> Route.Invalid
        sessionLive -> Route.SessionLive
        else -> Route.Forward
    }

    /** Index of the task whose top (or base) activity is [sessionClass], or -1. */
    fun sessionTaskIndex(tasks: List<Pair<String?, String?>>, sessionClass: String): Int =
        tasks.indexOfFirst { (top, base) -> top == sessionClass || base == sessionClass }

    /** Developer switch for creating shortcuts; off by default and after 「重置全部设置」. */
    fun enabled(context: Context): Boolean = context.getSharedPreferences(PREFS, 0).getBoolean(ENABLED_KEY, false)

    fun setEnabled(context: Context, on: Boolean) {
        context.getSharedPreferences(PREFS, 0).edit().putBoolean(ENABLED_KEY, on).apply()
    }

    fun shortcutId(source: TitleSource, id: String): String = "title:${source.id}:$id"

    /** The target of a shortcut intent's fields, or null when it is not one of ours or malformed. */
    fun target(action: String?, source: String?, id: String?, dir: String?, title: String?): Target? =
        parse(action, ACTION, source, id, dir, title)

    /** The game [TitleShortcutActivity] handed over ([ACTION_FORWARD]), or null. */
    fun forwarded(action: String?, source: String?, id: String?, dir: String?, title: String?): Target? =
        parse(action, ACTION_FORWARD, source, id, dir, title)

    fun forwarded(intent: Intent?): Target? = intent?.let {
        forwarded(it.action, it.getStringExtra(EXTRA_SOURCE), it.getStringExtra(EXTRA_ID), it.getStringExtra(EXTRA_DIR), it.getStringExtra(EXTRA_TITLE))
    }

    private fun parse(action: String?, expected: String, source: String?, id: String?, dir: String?, title: String?): Target? {
        if (action != expected) return null
        val kind = TitleSource.fromId(source) ?: return null
        val name = id?.takeIf { DirectTitleIds.isValid(it) } ?: return null
        val library = dir?.takeIf { it.isNotBlank() && File(it).isAbsolute } ?: return null
        return Target(kind, name, library, title?.takeIf { it.isNotBlank() } ?: name)
    }

    fun target(intent: Intent?): Target? = intent?.let {
        target(it.action, it.getStringExtra(EXTRA_SOURCE), it.getStringExtra(EXTRA_ID), it.getStringExtra(EXTRA_DIR), it.getStringExtra(EXTRA_TITLE))
    }

    /** Drops the shortcut fields so a recreated activity does not open the game again. */
    fun consume(intent: Intent) {
        if (intent.action == ACTION || intent.action == ACTION_FORWARD) intent.action = Intent.ACTION_MAIN
        listOf(EXTRA_SOURCE, EXTRA_ID, EXTRA_DIR, EXTRA_TITLE).forEach(intent::removeExtra)
    }

    /**
     * The row of [target] in a fresh scan: the same source and id, preferring the same library
     * folder (a copy found in another folder is still that game, e.g. after a card was swapped).
     * Null when the id is gone; then nothing starts.
     */
    fun find(target: Target, rows: List<TitleRow>): TitleRow? {
        val same = rows.filter { it.source == target.source && it.id == target.id }
        val dir = canonical(File(target.libraryDir))
        return same.firstOrNull { canonical(it.libraryDir) == dir } ?: same.firstOrNull()
    }

    /** The pinned shortcut's intent: only the invisible relay, never [MainActivity] directly. */
    fun intent(context: Context, row: TitleRow): Intent = Intent(context, TitleShortcutActivity::class.java)
        .setAction(ACTION)
        .putExtra(EXTRA_SOURCE, row.source.id)
        .putExtra(EXTRA_ID, row.id)
        .putExtra(EXTRA_DIR, row.libraryDir.absolutePath)
        .putExtra(EXTRA_TITLE, row.title)

    /**
     * Relay → home. REORDER_TO_FRONT brings an existing [MainActivity] forward without recreating
     * it or clearing anything above it (no CLEAR_TOP / CLEAR_TASK); NEW_TASK because the relay
     * runs in its own task.
     */
    fun forwardIntent(context: Context, target: Target): Intent = Intent(context, MainActivity::class.java)
        .setAction(ACTION_FORWARD)
        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_REORDER_TO_FRONT)
        .putExtra(EXTRA_SOURCE, target.source.id)
        .putExtra(EXTRA_ID, target.id)
        .putExtra(EXTRA_DIR, target.libraryDir)
        .putExtra(EXTRA_TITLE, target.title)

    /** Asks the launcher to pin [row]; [cover] (any size) becomes a square icon, else the app icon. */
    fun pin(activity: Activity, row: TitleRow, cover: Bitmap?): Pin {
        val manager = activity.getSystemService(ShortcutManager::class.java) ?: return Pin.Unsupported
        if (!manager.isRequestPinShortcutSupported) return Pin.Unsupported
        val icon = cover?.let { runCatching { Icon.createWithBitmap(square(it)) }.getOrNull() }
            ?: Icon.createWithResource(activity, R.mipmap.os_launcher)
        val info = ShortcutInfo.Builder(activity, shortcutId(row.source, row.id))
            .setShortLabel(label(row.title, SHORT_LABEL))
            .setLongLabel(label(row.title, LONG_LABEL))
            .setIcon(icon)
            .setIntent(intent(activity, row))
            .build()
        return if (runCatching { manager.requestPinShortcut(info, null) }.getOrDefault(false)) Pin.Requested else Pin.Failed
    }

    /** Launchers cut long labels; keep whole characters. */
    fun label(title: String, max: Int): String {
        val text = title.trim().ifEmpty { uiText(R.string.files_game) }
        return if (text.codePointCount(0, text.length) <= max) text
        else text.substring(0, text.offsetByCodePoints(0, max - 1)) + "…"
    }

    /** Centre square of a [w]×[h] image: left, top, side. */
    fun squareCrop(w: Int, h: Int): Triple<Int, Int, Int> {
        val side = minOf(w, h)
        return Triple((w - side) / 2, (h - side) / 2, side)
    }

    private fun square(src: Bitmap): Bitmap {
        val (x, y, side) = squareCrop(src.width, src.height)
        val crop = Bitmap.createBitmap(src, x, y, side, side)
        return if (side <= ICON_PX) crop else Bitmap.createScaledBitmap(crop, ICON_PX, ICON_PX, true)
    }

    private fun canonical(file: File): String = runCatching { file.canonicalPath }.getOrDefault(file.absolutePath)

    private const val SHORT_LABEL = 10
    private const val LONG_LABEL = 25
    private const val ICON_PX = 256
}
