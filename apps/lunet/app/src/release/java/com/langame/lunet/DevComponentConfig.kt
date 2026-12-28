package com.langame.lunet

import android.content.Context

/** Release twin of the debug development settings: everything disabled. */
internal object DevComponentConfig {
    val trustedKeyHex: String? = null
    const val allowDevHttp: Boolean = false
    const val adbAutomation: Boolean = false
    const val previewUiIntents: Boolean = false

    @Suppress("UNUSED_PARAMETER")
    fun devTier(context: Context): String? = null
}
