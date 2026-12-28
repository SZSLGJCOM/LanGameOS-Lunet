package com.langame.lunet

import android.content.ComponentCallbacks2

/** Hiding the UI releases artwork. Only a running-low signal pauses future prefetch. */
internal enum class MemoryTrim {
    Ignore, Background, RunningLow;

    companion object {
        // Android 10–13 still report the running levels below TRIM_MEMORY_UI_HIDDEN.
        @Suppress("DEPRECATION")
        fun from(level: Int): MemoryTrim = when {
            level >= ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN -> Background
            level >= ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW -> RunningLow
            else -> Ignore
        }
    }
}
