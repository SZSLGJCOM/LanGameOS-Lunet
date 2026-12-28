package com.langame.lunet

import android.app.Activity
import android.content.Context
import android.os.StatFs

/**
 * Low-space reminder before a Linux session starts. The launch points live in the home screen
 * (another owner's file), so this is a standalone call: wrap the launch in [confirm]. With enough
 * space the launch runs at once; otherwise the player chooses: clean up first, start anyway, or
 * cancel. Nothing is deleted here.
 */
internal object LaunchSpaceGuard {
    fun freeBytes(context: Context): Long =
        runCatching { StatFs(context.filesDir.absolutePath).availableBytes }.getOrDefault(Long.MAX_VALUE)

    fun level(context: Context): LowSpace.Level = LowSpace.level(freeBytes(context))

    /** Main thread. */
    fun confirm(activity: Activity, launch: () -> Unit) {
        val free = freeBytes(activity)
        val level = LowSpace.level(free)
        if (level == LowSpace.Level.Ok) {
            launch()
            return
        }
        LunetSheet(activity, LowSpace.title(level))
            .text(LowSpace.message(level, free))
            .action(uiText(R.string.storage_launch_clean), description = uiText(R.string.storage_launch_clean_desc), icon = R.drawable.ic_settings) {
                StorageScreen(activity).show()
            }
            .action(uiText(R.string.storage_launch_anyway), description = uiText(R.string.storage_launch_anyway_desc)) { launch() }
            .action(uiText(R.string.action_cancel)) {}
            .show()
    }
}
