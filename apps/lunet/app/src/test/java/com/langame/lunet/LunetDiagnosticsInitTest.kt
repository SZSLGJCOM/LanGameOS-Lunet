package com.langame.lunet

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class LunetDiagnosticsInitTest {
    @Test
    fun runtimeProcessSkipsFullDiagnosticInitialize() {
        assertTrue(LunetDiagnosticsInit.isRuntimeProcess("com.langame.lunet:runtime"))
        assertFalse(LunetDiagnosticsInit.isRuntimeProcess("com.langame.lunet"))
        assertFalse(LunetDiagnosticsInit.isRuntimeProcess("com.langame.lunet:runtime-helper"))
        assertFalse(LunetDiagnosticsInit.shouldInitializeDiagnostics("com.langame.lunet:runtime"))
        assertTrue(LunetDiagnosticsInit.shouldInitializeDiagnostics("com.langame.lunet"))
    }
}
