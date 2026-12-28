package com.langame.lunet

import org.junit.Assert.*
import org.junit.Test

class SetupCatalogPickTest {
    @Test fun cancellationRejectsLateSuccessAndDuplicateCancel() {
        var imported = 0
        var cancelled = 0
        val pick = SetupCatalogPick({ imported++ }, { cancelled++ })
        assertTrue(pick.cancel())
        assertFalse(pick.imported())
        assertFalse(pick.cancel())
        assertFalse(pick.pending)
        assertEquals(0, imported)
        assertEquals(1, cancelled)
    }
    @Test fun successIsTerminalBeforeReentryAndCancellation() {
        var imported = 0
        lateinit var pick: SetupCatalogPick
        pick = SetupCatalogPick({ imported++; assertFalse(pick.imported()); assertFalse(pick.cancel()) }, { fail() })
        assertTrue(pick.imported())
        assertFalse(pick.imported())
        assertEquals(1, imported)
    }
    @Test fun throwingContinuationCannotBeAuthorizedAgain() {
        val failure = IllegalStateException("synthetic continuation")
        val pick = SetupCatalogPick({ throw failure }, { fail() })
        try { pick.imported(); fail() } catch (actual: IllegalStateException) { assertSame(failure, actual) }
        assertFalse(pick.imported())
        assertFalse(pick.cancel())
    }
    private fun catalog(): Pair<SetupStorageReturn, SetupPlan.Install> {
        val plan = SetupPlan.Install(listOf(SetupItem("rootfs", "required", "1", 100)), listOf(SetupItem("wine", "optional", "1", 30, 10)))
        val first = SetupStorageReturn(plan, emptySet())
        assertTrue(first.recheck())
        val pending = (first.route(SetupPlan.NoCatalog, 0) as SetupStorageReturn.Step.NoCatalog).pending
        assertTrue(pending.beginCatalogPick())
        return pending to plan
    }
    @Test fun cancelledCatalogIntentCannotBeRevivedByLateImport() {
        val (pending, plan) = catalog()
        val pick = SetupCatalogPick({ assertTrue(pending.catalogPicked()); pending.route(plan, 999); fail("Late import") }, pending::cancelCatalog)
        assertTrue(pick.cancel())
        assertFalse(pick.imported())
        assertFalse(pending.catalogPicked())
        assertNull(pending.route(SetupPlan.Ready, 999))
    }
    @Test fun importedCatalogPreservesExplicitOffAndStillRequiresConfirmation() {
        val (pending, plan) = catalog()
        var next: SetupStorageReturn? = null
        val pick = SetupCatalogPick({ assertTrue(pending.catalogPicked()); next = (pending.route(plan, 999) as SetupStorageReturn.Step.Install).pending }, pending::cancelCatalog)
        assertTrue(pick.imported())
        assertTrue(next!!.chosen.isEmpty())
        assertEquals(plan.items, next!!.items)
        var starts = 0
        assertEquals(0, starts)
        assertTrue(next!!.confirmInstall { starts++ })
        assertFalse(next!!.confirmInstall { starts++ })
        assertEquals(1, starts)
    }
    @Test fun importedReadyNeverContinuesUntilExplicitConfirmation() {
        val (pending, _) = catalog()
        var ready: SetupStorageReturn.Step.Ready? = null
        var starts = 0
        val pick = SetupCatalogPick({ assertTrue(pending.catalogPicked()); ready = pending.route(SetupPlan.Ready, 999) as SetupStorageReturn.Step.Ready }, pending::cancelCatalog)
        assertTrue(pick.imported())
        assertEquals(0, starts)
        assertTrue(ready!!.confirm { starts++ })
        assertFalse(ready!!.confirm { starts++ })
        assertEquals(1, starts)
    }
}
