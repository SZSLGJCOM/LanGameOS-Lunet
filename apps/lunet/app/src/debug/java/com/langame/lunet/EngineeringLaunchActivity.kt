package com.langame.lunet

import android.app.Activity
import android.content.Intent
import android.os.Bundle
import android.util.Log

/** Token-protected debug entry point for cold-start and presentation probes. */
class EngineeringLaunchActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val ok = intent?.action == ACTION &&
            EngineeringToken.matches(this, intent.getStringExtra(EXTRA_TOKEN))
        if (!ok) {
            finish()
            return
        }
        val kind = LinuxSessionActivity.guestKind(intent)
        val type = when (val requested = GuestSessionType.fromKind(kind)) {
            GuestSessionType.STEAM, GuestSessionType.X11ECHO, GuestSessionType.XIMECHO -> requested
            else -> GuestSessionType.VKCUBE
        }
        if (intent.hasExtra(EngineeringGuestEnv.MENU_REQUEST)) {
            // The receiver of this intent runs in :runtime. Do not depend on a
            // separate broadcast or this process's in-memory environment bag.
            if (intent.getStringExtra(EngineeringGuestEnv.MENU_REQUEST) == "1" &&
                type == GuestSessionType.X11ECHO && LinuxSessionService.currentHandle() == 0L) {
                startActivity(Intent(this, LinuxSessionActivity::class.java)
                    .putExtra(LinuxSessionActivity.EXTRA_TYPE, GuestSessionType.X11ECHO.code)
                    .putExtra(EngineeringGuestEnv.MENU_REQUEST, "1")
                    .putExtra(EXTRA_TOKEN, intent.getStringExtra(EXTRA_TOKEN)))
            } else Log.i(TAG, "menu launch rejected: expected idle x11echo")
            finish()
            return
        }
        val launchEnv = EngineeringGuestEnv.collectLaunchExtras { key -> intent.getStringExtra(key) }
        if (launchEnv.accepted.isNotEmpty() || launchEnv.rejected.isNotEmpty()) {
            EngineeringGuestEnv.mergeMemory(launchEnv.accepted)
            Log.i(TAG, "launch ${launchEnv.describe()}")
            launchEnv.rejected.forEach { (key, why) ->
                Log.i(TAG, "engineering-guest-env rejected key=$key reason=$why")
            }
        }
        Thread({
            val ready = runCatching {
                ComponentManager.recover(this)
                val profiles = ComponentManager.status(this).optJSONObject("profiles")
                profiles?.optString(HomeReadiness.profileName(type)) == HomeReadiness.READY
            }.getOrDefault(false)
            GpuCapabilityProbe.runAndLog(
                this,
                streamAvailable = false,
                localReady = ready,
                devTier = DevComponentConfig.devTier(this),
            )
            runOnUiThread {
                val next = Intent(this, LinuxSessionActivity::class.java)
                    .putExtra(LinuxSessionActivity.EXTRA_TYPE, if (type == GuestSessionType.XIMECHO) kind else type.code)
                LunetPresentEnv.copyExtras(intent, next)
                startActivity(next)
                finish()
            }
        }, "lunet-eng-gpu-route").start()
    }

    companion object {
        const val ACTION = "com.langame.lunet.action.ENGINEERING_LAUNCH"
        const val EXTRA_TOKEN = "token"
        private const val TAG = "LunetEngLaunch"
    }
}
