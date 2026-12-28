package com.langame.lunet

import android.app.ApplicationExitInfo
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AndroidExitDiagnosticsTest {
    @Test
    fun lowMemoryIsAPersistableCategoryNotACrash() {
        assertEquals(
            AndroidExitDiagnostics.CATEGORY_LOW_MEMORY,
            AndroidExitDiagnostics.category(ApplicationExitInfo.REASON_LOW_MEMORY),
        )
        assertEquals("low_memory", AndroidExitDiagnostics.category(DiagnosticTriage.EXIT_LOW_MEMORY))
        assertEquals("application_error", AndroidExitDiagnostics.category(ApplicationExitInfo.REASON_CRASH))
        assertEquals("native_crash", AndroidExitDiagnostics.category(ApplicationExitInfo.REASON_CRASH_NATIVE))
        assertEquals("hang", AndroidExitDiagnostics.category(ApplicationExitInfo.REASON_ANR))
        assertNull(AndroidExitDiagnostics.category(1))
        assertNull(AndroidExitDiagnostics.category(ApplicationExitInfo.REASON_PERMISSION_CHANGE))
        assertTrue(AndroidExitDiagnostics.message("low_memory").contains("ApplicationExitInfo"))
        assertTrue(AndroidExitDiagnostics.message("low_memory").contains("does not include lmkd or killinfo"))
        assertFalse(AndroidExitDiagnostics.message("low_memory").contains("crash"))
    }

    @Test
    fun packageRecordsConfirmedLowMemoryAndNeverClaimsLmkd() {
        val older = AndroidExitDiagnostics.RecordedExit(1_000L, ApplicationExitInfo.REASON_LOW_MEMORY, 0, "older", 100)
        val crashLater = AndroidExitDiagnostics.RecordedExit(3_000L, ApplicationExitInfo.REASON_CRASH, 0, "crash", 100)
        val newer = AndroidExitDiagnostics.RecordedExit(2_000L, ApplicationExitInfo.REASON_LOW_MEMORY, 9, "lmk from OS", 125)
        val field = AndroidExitDiagnostics.lowMemoryForPackage(30, listOf(older, crashLater, newer))
        assertTrue(field.available)
        assertEquals("android_application_exit_info", field.source)
        assertEquals(ApplicationExitInfo.REASON_LOW_MEMORY, field.reasonCode)
        assertEquals(2_000L, field.occurredAtUnixMs)
        assertEquals(9, field.exitStatus)
        assertEquals("lmk from OS", field.description)
        assertEquals(125, field.importance)
        assertNull(field.unavailableReason)
        assertFalse(field.lmkdCollected)
        assertFalse(field.killinfoCollected)
        assertTrue(field.note.contains("does not include lmkd or killinfo"))
    }

    @Test
    fun packageExplainsWhenLowMemoryCannotBeObtained() {
        assertUnavailable(
            AndroidExitDiagnostics.lowMemoryForPackage(29, listOf(
                AndroidExitDiagnostics.RecordedExit(1L, ApplicationExitInfo.REASON_LOW_MEMORY, 0, "ignored below API 30", 100),
            )),
            "android_api_below_30",
        )
        assertUnavailable(AndroidExitDiagnostics.lowMemoryForPackage(30, null), "application_exit_info_unavailable")
        assertUnavailable(AndroidExitDiagnostics.lowMemoryForPackage(30, emptyList()), "no_confirmed_low_memory_record")
        assertUnavailable(
            AndroidExitDiagnostics.lowMemoryForPackage(30, listOf(
                AndroidExitDiagnostics.RecordedExit(5L, ApplicationExitInfo.REASON_CRASH, 0, "not low memory", 100),
                AndroidExitDiagnostics.RecordedExit(6L, ApplicationExitInfo.REASON_ANR, 0, "not low memory", 100),
            )),
            "no_confirmed_low_memory_record",
        )
    }

    private fun assertUnavailable(field: AndroidExitDiagnostics.LowMemoryPackageField, reason: String) {
        assertFalse(field.available)
        assertEquals(reason, field.unavailableReason)
        assertFalse(field.lmkdCollected)
        assertFalse(field.killinfoCollected)
        assertTrue(field.note.contains("does not include lmkd or killinfo"))
        assertNull(field.source)
        assertNull(field.reasonCode)
    }
}
