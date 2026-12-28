package com.langame.lunet

import android.app.ActivityManager
import android.os.Bundle
import android.widget.Toast

/**
 * Invisible relay for game shortcuts ([GameShortcuts]). Declared with a NoDisplay theme, its own
 * (empty) task affinity, `excludeFromRecents` and `noHistory`, so whatever task flags the launcher
 * adds apply to this throwaway task only; the session's task is never cleared or recreated.
 *
 * - Malformed shortcut: a short notice, nothing opens.
 * - A Linux session runs: refused with a notice; the session's existing task is moved to the
 *   front as it is (`AppTask.moveToFront`, no new intent, no extras for [LinuxSessionActivity]).
 * - Otherwise the checked source / id goes to [MainActivity] ([GameShortcuts.forwardIntent]),
 *   which starts it through the home's own checks.
 * It always finishes in [onCreate] (required by the NoDisplay theme).
 *
 * Exported (`exported="true"`, the launcher has to start it) — safe only while it keeps to this:
 * it accepts our own [GameShortcuts.ACTION] alone, checks every field ([GameShortcuts.target]:
 * source, id, folder, title) and trusts no other extra. What it forwards is rebuilt from the
 * checked fields, and [MainActivity] only acts on a game the rescan finds again.
 */
class TitleShortcutActivity : LunetActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val target = GameShortcuts.target(intent)
        try {
            when (GameShortcuts.route(target, LinuxSessionService.currentHandle() != 0L)) {
                GameShortcuts.Route.Invalid -> notice(GameShortcuts.INVALID)
                GameShortcuts.Route.SessionLive -> {
                    notice(GameShortcuts.SESSION_LIVE)
                    bringSessionToFront()
                }
                GameShortcuts.Route.Forward -> startActivity(GameShortcuts.forwardIntent(this, target!!))
            }
        } catch (_: Exception) {
            notice(GameShortcuts.INVALID)
        } finally {
            finish()
        }
    }

    private fun notice(text: String) {
        Toast.makeText(applicationContext, text, Toast.LENGTH_LONG).show()
    }

    private fun bringSessionToFront() {
        val tasks = runCatching { getSystemService(ActivityManager::class.java)?.appTasks.orEmpty() }.getOrDefault(emptyList())
        val infos = tasks.map { task ->
            runCatching { task.taskInfo?.let { it.topActivity?.className to it.baseActivity?.className } }.getOrNull() ?: (null to null)
        }
        val index = GameShortcuts.sessionTaskIndex(infos, LinuxSessionActivity::class.java.name)
        if (index >= 0) runCatching { tasks[index].moveToFront() }
    }
}
