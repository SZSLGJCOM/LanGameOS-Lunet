package com.langame.lunet

import org.junit.Assert.*
import org.junit.Test

class SetupStorageReturnTest {
    private val required = SetupItem("rootfs", "required", "1", 100, 40)
    private val optional = SetupItem("wine", "optional", "2", 50, 10)
    private val plan = SetupPlan.Install(listOf(required), listOf(optional))

    @Test fun returnRecomputesWithFreshFreeBytesUsingExistingFormula() {
        val p = SetupStorageReturn(plan, setOf("optional"))
        assertEquals(SetupSpace(100, 160, 550, 40), p.space(40))
        assertTrue(p.openStorage()); assertTrue(p.returnedFromStorage()); assertTrue(p.completeCheck())
        assertEquals(SetupSpace(100, 160, 550, 600), p.space(600))
        assertEquals(0L, p.space(600).installShortfall); assertEquals(0L, p.space(600).shortfall)
    }
    @Test fun cancelStorageRetainsPlanChoicesAndPartialDownloads() {
        val p = SetupStorageReturn(plan, setOf("optional")); p.openStorage(); p.returnedFromStorage()
        assertSame(plan, p.plan); assertEquals(setOf("optional"), p.chosen)
        assertEquals(listOf(required, optional), p.items); assertEquals(40L, p.items.first().downloaded)
    }
    @Test fun removedStartedOptionalIsNotSilentlyReselected() {
        assertEquals(setOf("optional"), plan.startedOptional)
        val p = SetupStorageReturn(plan, emptySet()); p.openStorage(); p.returnedFromStorage(); p.completeCheck()
        assertTrue(p.chosen.isEmpty()); assertEquals(listOf(required), p.items)
        assertEquals(SetupSpace(60, 160, 360, 400), p.space(400))
    }
    @Test fun mutableCallerSetCannotAlterPendingChoices() {
        val choices = mutableSetOf("optional"); val p = SetupStorageReturn(plan, choices); choices.clear()
        assertEquals(setOf("optional"), p.chosen); assertEquals(listOf(required, optional), p.items)
    }
    @Test fun stillInsufficientRetainsExactExistingInstallShortfall() {
        val p = SetupStorageReturn(plan, setOf("optional")); p.openStorage(); p.returnedFromStorage(); p.completeCheck()
        assertEquals(120L, p.space(40).installShortfall); assertEquals(510L, p.space(40).shortfall)
    }
    @Test fun estimatedUnpackWarningPolicyIsNotRedefined() {
        val p = SetupStorageReturn(plan, setOf("optional"))
        assertEquals(0L, p.space(200).installShortfall); assertEquals(350L, p.space(200).shortfall)
    }
    @Test fun duplicateOpenReturnAndCompletionAreRejected() {
        val p = SetupStorageReturn(plan, emptySet())
        assertTrue(p.openStorage()); assertFalse(p.openStorage())
        assertTrue(p.returnedFromStorage()); assertFalse(p.returnedFromStorage())
        assertTrue(p.completeCheck()); assertFalse(p.completeCheck())
    }
    @Test fun directRecheckKeepsSameDraftWithoutOpeningStorage() {
        val p = SetupStorageReturn(plan, setOf("optional"))
        assertTrue(p.recheck()); assertFalse(p.openStorage()); assertTrue(p.completeCheck())
        assertEquals(setOf("optional"), p.chosen)
    }
    @Test fun returnBeforeOpenCannotInventAVisit() {
        val p = SetupStorageReturn(plan, emptySet())
        assertFalse(p.returnedFromStorage()); assertFalse(p.completeCheck()); assertTrue(p.openStorage())
    }
    @Test fun cancelledReadRejectsLateCompletionAndPopup() {
        val p = SetupStorageReturn(plan, setOf("optional")); assertTrue(p.recheck()); p.cancelCheck()
        assertFalse(p.completeCheck()); assertFalse(p.recheck()); assertEquals(setOf("optional"), p.chosen)
    }
    @Test fun completedReadCannotBeReenteredByLateDismiss() {
        val p = SetupStorageReturn(plan, emptySet()); p.recheck(); assertTrue(p.completeCheck()); p.cancelCheck()
        assertFalse(p.completeCheck()); assertFalse(p.openStorage())
    }
    @Test fun failedReadRetryRetainsDraftAndAcceptsOnlyNewCapacity() {
        val p = SetupStorageReturn(plan, setOf("optional")); p.recheck(); p.completeCheck()
        val retry = SetupStorageReturn(p.plan, p.chosen); assertTrue(retry.recheck()); assertTrue(retry.completeCheck())
        assertSame(plan, retry.plan); assertEquals(setOf("optional"), retry.chosen)
        assertEquals(SetupSpace(100, 160, 550, 800), retry.space(800))
    }
    @Test fun clearedPartialDownloadsRefreshNativeSizesBeforeRecomputing() {
        val p = SetupStorageReturn(plan, setOf("optional"))
        assertEquals(0L, p.space(180).installShortfall)
        val current = SetupPlan.Install(listOf(required.copy(downloaded = 0)), listOf(optional.copy(downloaded = 0)))
        val refreshed = p.refreshed(current)
        assertEquals(setOf("optional"), refreshed.chosen)
        assertEquals(SetupSpace(150, 200, 600, 180), refreshed.space(180))
        assertEquals(20L, refreshed.space(180).installShortfall)
    }
    @Test fun refreshedNativeVersionsAreUsedWithoutMutatingOriginalDraft() {
        val p = SetupStorageReturn(plan, setOf("optional"))
        val current = SetupPlan.Install(listOf(required.copy(version = "3", size = 200)), listOf(optional))
        val refreshed = p.refreshed(current)
        assertSame(current, refreshed.plan); assertSame(plan, p.plan)
        assertEquals("3", refreshed.items.first().version); assertEquals("1", p.items.first().version)
    }
    @Test fun noLongerAvailableOptionalIdsCannotBecomeStaleDownloads() {
        val p = SetupStorageReturn(plan, setOf("optional"))
        val current = SetupPlan.Install(listOf(required), emptyList())
        val refreshed = p.refreshed(current)
        assertTrue(refreshed.chosen.isEmpty()); assertEquals(listOf(required), refreshed.items)
    }
    @Test fun userRemovedOptionalStaysOffDespiteFreshStartedOptionalMetadata() {
        val p = SetupStorageReturn(plan, emptySet())
        val refreshed = p.refreshed(SetupPlan.Install(listOf(required), listOf(optional.copy(downloaded = 20))))
        assertEquals(setOf("optional"), refreshed.plan.startedOptional)
        assertTrue(refreshed.chosen.isEmpty()); assertEquals(listOf(required), refreshed.items)
    }
    @Test fun selectedIdBecomingRequiredIsNotDuplicatedAsOptional() {
        val p = SetupStorageReturn(plan, setOf("optional"))
        val refreshed = p.refreshed(SetupPlan.Install(listOf(required, optional), emptyList()))
        assertTrue(refreshed.chosen.isEmpty()); assertEquals(listOf(required, optional), refreshed.items)
    }

}
