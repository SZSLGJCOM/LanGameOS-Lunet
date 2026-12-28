package com.langame.lunet

import android.content.Context

/** Release twin of the debug engineering token: no engineering entry point is accepted. */
internal object EngineeringToken {
    @Suppress("UNUSED_PARAMETER")
    fun matches(context: Context, value: String?): Boolean = false
}
