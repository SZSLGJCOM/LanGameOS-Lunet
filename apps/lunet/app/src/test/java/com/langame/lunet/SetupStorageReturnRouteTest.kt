package com.langame.lunet

import org.junit.Assert.*
import org.junit.Test

/** Exercises the exact production route() used by the Flow diff, not a duplicate router/model. */
class SetupStorageReturnRouteTest {
    private val required = SetupItem("rootfs", "required", "1", 100, 40)
    private val off = SetupItem("off", "off", "1", 50, 10)
    private val on = SetupItem("on", "on", "1", 30, 0)
    private val plan = SetupPlan.Install(listOf(required), listOf(off, on))
    private fun checking() = SetupStorageReturn(plan, setOf("on")).also { assertTrue(it.recheck()) }
    private fun install(step: SetupStorageReturn.Step?) = (step as SetupStorageReturn.Step.Install).pending

    @Test fun blockedRetryPreservesExplicitOffAndOnInsteadOfStartedDefaults() {
        val blocked = checking().route(SetupPlan.Blocked(listOf(SetupBlock("slot", "noSource"))), 0) as SetupStorageReturn.Step.Blocked
        assertEquals(setOf("on"), blocked.pending.chosen); assertTrue(blocked.pending.recheck())
        val fresh = install(blocked.pending.route(plan, 800))
        assertEquals(setOf("on"), fresh.chosen); assertFalse("Partial off must stay off", "off" in fresh.chosen)
        assertEquals(listOf(required, on), fresh.items)
    }
    @Test fun noCatalogPickCallbackReturnsToSameDraftNotOrdinaryShow() {
        val pick = checking().route(SetupPlan.NoCatalog, 0) as SetupStorageReturn.Step.NoCatalog
        assertTrue(pick.pending.recheck())
        assertEquals(setOf("on"), install(pick.pending.route(plan, 600)).chosen)
    }
    @Test fun blockedThenNoCatalogThenInstallNeverReselectsPartialOptional() {
        val b = checking().route(SetupPlan.Blocked(emptyList()), 0) as SetupStorageReturn.Step.Blocked
        b.pending.recheck()
        val c = b.pending.route(SetupPlan.NoCatalog, 0) as SetupStorageReturn.Step.NoCatalog
        c.pending.recheck(); assertEquals(setOf("on"), install(c.pending.route(plan, 999)).chosen)
    }
    @Test fun blockedThenReadyRequiresOneExplicitConfirmation() {
        val b = checking().route(SetupPlan.Blocked(emptyList()), 0) as SetupStorageReturn.Step.Blocked
        b.pending.recheck(); val ready = b.pending.route(SetupPlan.Ready, 1000) as SetupStorageReturn.Step.Ready
        var starts = 0; assertEquals(0, starts)
        assertTrue(ready.confirm { starts++ }); assertFalse(ready.confirm { starts++ }); assertEquals(1, starts)
    }
    @Test fun noCatalogThenReadyDoesNotAutomaticallyInvokeOnReady() {
        val c = checking().route(SetupPlan.NoCatalog, 0) as SetupStorageReturn.Step.NoCatalog
        c.pending.recheck(); val ready = c.pending.route(SetupPlan.Ready, 0) as SetupStorageReturn.Step.Ready
        var starts = 0; assertEquals(0, starts); ready.cancel()
        assertFalse(ready.confirm { starts++ }); assertEquals(0, starts)
    }
    @Test fun queryFailureRetryKeepsSelectionAndRequiresFreshRoute() {
        val retry = checking().retryAfterFailure()!!
        assertEquals(setOf("on"), retry.chosen); assertTrue(retry.recheck())
        assertEquals(setOf("on"), install(retry.route(plan, 1000)).chosen)
    }
    @Test fun cancellingQueryRejectsLateReadyAndRetry() {
        val draft = checking(); draft.cancelCheck()
        assertNull(draft.route(SetupPlan.Ready, 999)); assertNull(draft.retryAfterFailure())
        assertFalse(draft.recheck())
    }
    @Test fun cancellingCatalogDraftPreventsItsLatePickCallback() {
        val c = checking().route(SetupPlan.NoCatalog, 0) as SetupStorageReturn.Step.NoCatalog
        c.pending.cancel(); assertFalse(c.pending.recheck()); assertNull(c.pending.route(plan, 999))
    }
    @Test fun duplicateStorageReturnAndQueryReplyCannotDeliverTwoDecisions() {
        val p = SetupStorageReturn(plan, setOf("on")); assertTrue(p.openStorage())
        assertTrue(p.returnedFromStorage()); assertFalse(p.returnedFromStorage())
        assertTrue(p.route(plan, 500) is SetupStorageReturn.Step.Install); assertNull(p.route(SetupPlan.Ready, 500))
    }
    @Test fun refreshedNativeMetadataRecomputesAfterActualPartialRemovalWithoutFormulaChange() {
        val fresh = plan.copy(items = listOf(required.copy(downloaded = 0)), optional = listOf(off.copy(downloaded = 0), on))
        val p = install(checking().route(fresh, 180))
        assertEquals(SetupSpace.of(listOf(required.copy(downloaded = 0), on), 180), p.space(180))
        assertEquals(20L, p.space(180).installShortfall)
        assertEquals(100L, p.items.first().remaining)
    }
    @Test fun newlyAvailablePartialIsNotAddedAndRemovedChoicesAreIntersected() {
        val fresh = plan.copy(optional = listOf(off, SetupItem("new", "new", "2", 5, 2)))
        val p = install(checking().route(fresh, 999)); assertTrue(p.chosen.isEmpty()); assertEquals(listOf(required), p.items)
    }
    @Test fun choiceChangeKeepsSingleIntentAndObsoletesOldConfirmation() {
        val p = SetupStorageReturn(plan, setOf("on")); val next = p.selected(emptySet())!!
        assertFalse(p.confirmInstall { fail("Old frame must not install") })
        var starts = 0; assertTrue(next.confirmInstall { starts++ }); assertFalse(next.confirmInstall { starts++ }); assertEquals(1, starts)
    }
    @Test fun readyCallbackReentryAndThrowCannotAuthorizeAnotherContinuation() {
        val ready = checking().route(SetupPlan.Ready, 0) as SetupStorageReturn.Step.Ready
        var n = 0
        try { ready.confirm { n++; assertFalse(ready.confirm { n++ }); throw IllegalStateException("synthetic") }; fail() }
        catch (expected: IllegalStateException) { assertEquals("synthetic", expected.message) }
        assertEquals(1, n); assertFalse(ready.confirm { n++ })
    }
    @Test fun catalogPickerRoundTripKeepsDraftAndRequiresConfirmationEvenForReady() {
        val c = checking().route(SetupPlan.NoCatalog, 0) as SetupStorageReturn.Step.NoCatalog
        assertTrue(c.pending.beginCatalogPick()); c.pending.cancelChoosing() // automatic sheet dismissal is not picker cancellation
        assertTrue(c.pending.catalogPicked()); assertFalse(c.pending.catalogPicked())
        val ready = c.pending.route(SetupPlan.Ready, 900) as SetupStorageReturn.Step.Ready
        var n = 0; assertEquals(0, n); assertTrue(ready.confirm { n++ }); assertFalse(ready.confirm { n++ }); assertEquals(1, n)
    }
    @Test fun cancelledCatalogPickerRejectsLatePickAndLateReady() {
        val c = checking().route(SetupPlan.NoCatalog, 0) as SetupStorageReturn.Step.NoCatalog
        c.pending.beginCatalogPick(); c.pending.cancelCatalog()
        assertFalse(c.pending.catalogPicked()); assertNull(c.pending.route(SetupPlan.Ready, 900))
    }

}
