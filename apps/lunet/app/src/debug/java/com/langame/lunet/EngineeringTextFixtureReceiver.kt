package com.langame.lunet

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.util.Log
import android.widget.Toast
import java.io.File

/** Device tests submit edits through the same [GuestImeAnchor] connection as the Android keyboard. */
class EngineeringTextFixtureReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != ACTION) return
        if (!EngineeringToken.matches(context, intent.getStringExtra(EXTRA_TOKEN))) {
            writeHostStatus(context, "rejected", "bad-token")
            Log.i(TAG, "guest text fixture rejected reason=bad-token")
            return
        }
        val caseId = intent.getStringExtra(EXTRA_CASE).orEmpty()
        if (caseId == CASE_SESSION_STOP) {
            Log.i(TAG, SessionStopDispatch.QUEUED_LOG)
            val app = context.applicationContext
            Thread({
                LinuxSessionService.stopLive()
                writeHostStatus(app, "stopped", "session-stop")
                Log.i(TAG, SessionStopDispatch.STOPPED_LOG)
            }, "lunet-xim-session-stop").start()
            return
        }
        if (caseId == CASE_FIXTURE_HOLD || caseId == CASE_FIXTURE_RUN) {
            val on = caseId == CASE_FIXTURE_HOLD
            LunetPresentEnv.setEngineeringEnv(LunetPresentEnv.EXTRA_CPU_SHM_FIXTURE_HOLD, if (on) "1" else "0")
            writeHostStatus(context, "ok", caseId)
            Log.i(TAG, "guest fixture-hold env=${if (on) 1 else 0} handle=${LinuxSessionService.currentHandle()}")
            return
        }
        if (caseId == CASE_FIXTURE_SIZE) {
            val width = dimExtra(intent, "width") ?: dimExtra(intent, LunetPresentEnv.EXTRA_CPU_SHM_FIXTURE_WIDTH)
            val height = dimExtra(intent, "height") ?: dimExtra(intent, LunetPresentEnv.EXTRA_CPU_SHM_FIXTURE_HEIGHT)
            if (width == null || height == null) {
                writeHostStatus(context, "rejected", "bad-size")
                Log.i(TAG, "guest fixture-size rejected reason=bad-size")
                return
            }
            LunetPresentEnv.setEngineeringEnv(LunetPresentEnv.EXTRA_CPU_SHM_FIXTURE_WIDTH, width)
            LunetPresentEnv.setEngineeringEnv(LunetPresentEnv.EXTRA_CPU_SHM_FIXTURE_HEIGHT, height)
            writeHostStatus(context, "ok", "fixture-size")
            Log.i(TAG, "guest fixture-size ${width}x${height} handle=${LinuxSessionService.currentHandle()}")
            return
        }
        if (caseId == CASE_SURFACE_REBUILD) {
            val handle = LinuxSessionService.currentHandle()
            if (!LinuxSessionActivity.engineeringRebuildSurface()) {
                writeHostStatus(context, "rejected", "no-activity")
                Log.i(TAG, "guest surface-rebuild rejected reason=no-activity handle=$handle")
                return
            }
            writeHostStatus(context, "ok", "surface-rebuild")
            Log.i(TAG, "guest surface-rebuild requested handle=$handle")
            return
        }
        if (caseId == CASE_SURFACE_WINDOW_SIZE) {
            val width = dimExtra(intent, "width")?.toIntOrNull()
            val height = dimExtra(intent, "height")?.toIntOrNull()
            if (width == null || height == null) {
                writeHostStatus(context, "rejected", "bad-window-size")
                Log.i(TAG, "guest surface-window-size rejected reason=bad-window-size")
                return
            }
            if (!LinuxSessionActivity.engineeringSetSurfaceWindowSize(width, height)) {
                writeHostStatus(context, "rejected", "no-activity")
                Log.i(TAG, "guest surface-window-size rejected reason=no-activity")
                return
            }
            writeHostStatus(context, "ok", "surface-window-size")
            Log.i(TAG, "guest surface-window-size requested ${width}x${height} handle=${LinuxSessionService.currentHandle()}")
            return
        }
        if (caseId == EngineeringGuestEnv.CASE_GUEST_ENV) {
            val extras = intent.extras
            val entries = extras?.keySet()?.mapNotNull { key ->
                // The device test runner can send the same option as a string, boolean or integer.
                @Suppress("DEPRECATION")
                val raw = extras.get(key) ?: return@mapNotNull null
                key to when (raw) {
                    true -> "1"
                    false -> "0"
                    else -> raw.toString()
                }
            }.orEmpty()
            val payload = intent.getStringExtra(EngineeringGuestEnv.EXTRA_GUEST_ENV)
            val result = EngineeringGuestEnv.collect(entries, payload)
            EngineeringGuestEnv.stageMemory(result.accepted)
            val status = if (result.accepted.isNotEmpty() || result.rejected.isEmpty()) "ok" else "rejected"
            val reason = if (result.accepted.isEmpty() && result.rejected.isNotEmpty()) "bad-guest-env" else "guest-env"
            writeHostStatus(context, status, reason)
            Log.i(TAG, result.describe())
            result.rejected.forEach { (key, why) ->
                Log.i(TAG, "engineering-guest-env rejected key=$key reason=$why")
            }
            return
        }
        val text = FIXTURES[caseId]
        if (text == null) {
            writeHostStatus(context, "rejected", "bad-case")
            Log.i(TAG, "guest text fixture rejected reason=bad-case")
            return
        }
        if (LinuxSessionService.currentHandle() == 0L) {
            writeHostStatus(context, "rejected", "no-handle")
            Log.i(TAG, "guest text fixture rejected reason=no-handle case=$caseId")
            return
        }
        val ic = LinuxSessionActivity.engineeringInputConnection()
        if (ic == null) {
            writeHostStatus(context, "rejected", "no-ime")
            Log.i(TAG, "guest text fixture rejected reason=no-ime case=$caseId")
            return
        }
        val utf8Len = text.toByteArray(Charsets.UTF_8).size
        val scalars = text.codePointCount(0, text.length)
        try {
            writeHostStatus(context, "busy", "ime-sequence")
            when (caseId) {
                "xim-finish-only" -> {
                    ic.beginBatchEdit()
                    ic.setComposingText(text, 1)
                    ic.finishComposingText()
                    ic.endBatchEdit()
                }
                "xim-empty-cancel" -> {
                    ic.beginBatchEdit()
                    ic.setComposingText(text, 1)
                    ic.setComposingText("", 1)
                    ic.finishComposingText()
                    ic.endBatchEdit()
                }
                "xim-finish-then-repeat" -> {
                    ic.beginBatchEdit()
                    ic.setComposingText(text, 1)
                    ic.finishComposingText()
                    ic.endBatchEdit()
                    ic.commitText(text, 1)
                    ic.commitText(text, 1)
                }
                else -> {
                    ic.beginBatchEdit()
                    val first = if (text.isEmpty()) text else String(intArrayOf(text.codePointAt(0)), 0, 1)
                    ic.setComposingText(first, 1)
                    ic.setComposingText(text, 1)
                    ic.commitText(text, 1)
                    ic.endBatchEdit()
                }
            }
            Log.i(TAG, "guest text fixture case=$caseId utf8_len=$utf8Len scalars=$scalars via=input-connection")
        } catch (failure: IllegalStateException) {
            val reason = failure.message ?: "rejected"
            writeHostStatus(context, "rejected", reason)
            Log.i(TAG, "guest text fixture rejected reason=$reason case=$caseId")
            Toast.makeText(context, "文字未发送：${failure.message}", Toast.LENGTH_LONG).show()
        }
    }

    companion object {
        const val ACTION = "com.langame.lunet.action.ENGINEERING_TEXT_FIXTURE"
        const val EXTRA_TOKEN = "token"
        const val EXTRA_CASE = "case"
        private const val CASE_SESSION_STOP = "session-stop"
        private const val CASE_FIXTURE_HOLD = "fixture-hold"
        private const val CASE_FIXTURE_RUN = "fixture-run"
        private const val CASE_FIXTURE_SIZE = "fixture-size"
        private const val CASE_SURFACE_REBUILD = "surface-rebuild"
        private const val CASE_SURFACE_WINDOW_SIZE = "surface-window-size"
        private const val TAG = "LunetTextFixture"

        private fun dimExtra(intent: Intent, key: String): String? {
            intent.getStringExtra(key)?.trim()?.takeIf { it.isNotEmpty() }?.let { return it }
            if (!intent.hasExtra(key)) return null
            val value = intent.getIntExtra(key, Int.MIN_VALUE)
            return if (value == Int.MIN_VALUE) null else value.toString()
        }
        internal val FIXTURES = mapOf(
            "zh" to "\u4E2D\u6587",
            "repeat" to "\u4E2D\u4E2D\u4E2D",
            "nine" to "\u4E00\u4E8C\u4E09\u56DB\u4E94\u516D\u4E03\u516B\u4E5D",
            "emoji" to "\uD83D\uDE00",
            "ascii" to "ok",
            "overflow17" to "\u7532\u4E59\u4E19\u4E01\u620A\u5DF1\u5E9A\u8F9B\u58EC\u7678\u5B50\u4E11\u5BC5\u536F\u8FB0\u5DF3\u5348",
            "mixed-overflow" to "ok\u7532\u4E59\u4E19\u4E01\u620A\u5DF1\u5E9A\u8F9B\u58EC\u7678\u5B50\u4E11\u5BC5\u536F\u8FB0\u5DF3\u5348",
            "extra" to "\u9F99",
            "xim-unicode" to "\u7532\u4E59\u4E19\u4E01\u620A\u5DF1\u5E9A\u8F9B\u58EC\u7678\u5B50\u4E11\u5BC5\u536F\u8FB0\u5DF3\u5348\uD83D\uDE00\u4E2D\u4E2D\u4E2D",
            "xim-finish-only" to "\u4E2D\u6587",
            "xim-empty-cancel" to "\u4E2D",
            "xim-finish-then-repeat" to "\u7532"
        )

        private fun writeHostStatus(context: Context, status: String, reason: String) {
            val dir = File(context.filesDir, "guest/run")
            if (!dir.exists()) dir.mkdirs()
            val target = File(dir, "xim-host-status")
            val tmp = File(dir, "xim-host-status.tmp")
            tmp.writeText("status=$status reason=$reason\n")
            if (target.exists()) target.delete()
            if (!tmp.renameTo(target)) {
                target.writeText("status=$status reason=$reason\n")
                tmp.delete()
            }
        }
    }
}
