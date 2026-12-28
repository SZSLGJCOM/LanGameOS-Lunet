package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class FailureHelpTest {
    @Test
    fun knownRefusalsExplainAPlayerActionWithoutTechnicalErrors() {
        val codes = listOf("anti_cheat", "launcher_required", "wine_arch_missing", "exe_not_windows", "exe_not_found",
            "install_dir_missing", "install_incomplete", TitleShadowing.LAUNCH_ERROR)
        for (code in codes) {
            val help = FailureHelp.forTitle(code)
            assertTrue(help.advice.isNotBlank())
            assertEquals(HomeTitles.blockedLabel(code), help.label)
            assertFalse(code, help.action == FailureHelp.Action.Diagnostics)
            for (term in listOf(code, "http", "www.", "SOFA", "LINK", "Orbit", "模拟器", "账号", "微信")) {
                assertFalse(term, term in help.advice)
            }
        }
        assertFalse("导入" in FailureHelp.forTitle("anti_cheat").advice)
        assertEquals(FailureHelp.Action.Rescan, FailureHelp.forTitle("install_dir_missing").action)
        assertEquals(FailureHelp.Action.Updates, FailureHelp.forTitle("wine_arch_missing").action)
    }

    @Test
    fun unknownReasonsKeepDiagnosticsAvailable() {
        for (code in listOf(null, "", "something_new")) {
            val help = FailureHelp.forTitle(code)
            assertEquals(HomeUiText.titleUnavailable, help.label)
            assertEquals(FailureHelp.Action.Diagnostics, help.action)
        }
    }

    @Test
    fun importRecoveryKeepsRawProviderDetailsOutOfTheSummary() {
        val path = "/mnt/other/private/saved"
        for (reason in ImportFailureReason.entries) {
            val detail = if (reason == ImportFailureReason.NoSpace) "还需 2 GB" else path
            val failed = LocalGameImportResult.Failed(TitleSource.Local, "Game", reason, detail)
            val message = HomeImport.failure(failed)
            assertFalse(message.lines.any { path in it })
            when (reason) {
                ImportFailureReason.Busy, ImportFailureReason.Cancelled -> assertNull(message.recovery)
                ImportFailureReason.NoSpace -> {
                    assertTrue("还需 2 GB" in message.lines)
                    assertEquals(ImportRecovery.Storage, message.recovery)
                }
                ImportFailureReason.Io -> assertEquals(ImportRecovery.Diagnostics, message.recovery)
                else -> {
                    assertEquals(path, message.detail)
                    assertEquals(ImportRecovery.ChooseFolder, message.recovery)
                }
            }
        }
    }

    @Test
    fun cancellationAndShadowedCopiesDoNotPromptForDiagnostics() {
        val report = ImportReport(TitleSource.Local, emptyList())
        fun action(result: ImportReport) = (HomeImport.decide(result) as ImportDecision.Show).message.recovery
        assertEquals(ImportRecovery.ChooseFolder, action(report))
        assertNull(action(report.copy(cancelled = true)))
        assertNull(action(report.copy(shadowed = listOf("Game"))))
        assertEquals(ImportRecovery.Diagnostics, action(report.copy(failure = HomeImport.unexpected("provider failed"))))
    }
}
