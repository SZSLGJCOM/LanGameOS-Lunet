package com.langame.lunet

import android.app.Activity
import android.content.Intent

/** Open the stream tab only. The player still chooses a computer and starts playback. */
internal object LocalFailureStreamEntry {
    const val EXTRA = "com.langame.lunet.extra.OPEN_STREAM_FROM_LOCAL_FAILURE"

    fun open(activity: Activity) {
        if (activity is MainActivity) {
            activity.openStreamTabFromLocalFailure()
            return
        }
        activity.startActivity(
            Intent(activity, MainActivity::class.java)
                .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
                .putExtra(EXTRA, true),
        )
        if (activity is LinuxSessionActivity) activity.finish()
    }
}
