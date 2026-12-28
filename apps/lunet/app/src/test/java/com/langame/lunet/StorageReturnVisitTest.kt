package com.langame.lunet

import org.junit.Assert.*
import org.junit.Test

class StorageReturnVisitTest {
    @Test fun currentPrimaryReturnsExactlyOnce() {
        val v = StorageReturnVisit(); val token = v.replacePrimary()!!
        assertTrue(v.dismissPrimary(token)); assertFalse(v.dismissPrimary(token)); assertFalse(v.open)
        assertNull(v.replacePrimary())
    }
    @Test fun statisticsToSummaryReplacementIsNotUserReturn() {
        val v = StorageReturnVisit(); val old = v.replacePrimary()!!; val current = v.replacePrimary()!!
        assertFalse(v.dismissPrimary(old)); assertTrue(v.open); assertTrue(v.dismissPrimary(current))
    }
    @Test fun lateObsoleteDismissesCannotCloseNewPrimary() {
        val v = StorageReturnVisit(); val first = v.replacePrimary()!!; val second = v.replacePrimary()!!
        val current = v.replacePrimary()!!
        assertFalse(v.dismissPrimary(second)); assertFalse(v.dismissPrimary(first)); assertTrue(v.open)
        assertTrue(v.dismissPrimary(current))
    }
    @Test fun cancellingStatisticsPreventsLateUiReplacement() {
        val v = StorageReturnVisit(); assertTrue(v.dismissPrimary(v.replacePrimary()!!)); assertNull(v.replacePrimary())
    }
    @Test fun unissuedAndUnknownTokensDoNotReturn() {
        val v = StorageReturnVisit(); assertFalse(v.dismissPrimary(0)); val current = v.replacePrimary()!!
        assertFalse(v.dismissPrimary(current + 1)); assertTrue(v.open)
    }
    @Test fun separateStorageVisitsDoNotShareGlobalState() {
        val a = StorageReturnVisit(); val b = StorageReturnVisit()
        assertTrue(a.dismissPrimary(a.replacePrimary()!!)); assertTrue(b.open)
        assertTrue(b.dismissPrimary(b.replacePrimary()!!))
    }
    @Test fun internalReplacementDoesNotRecheckButFinalCloseRechecksOnce() {
        val plan = SetupPlan.Install(listOf(SetupItem("r", "r", "1", 100)))
        val p = SetupStorageReturn(plan, emptySet()); val v = StorageReturnVisit(); p.openStorage()
        val old = v.replacePrimary()!!; val current = v.replacePrimary()!!
        var reads = 0; var confirmations = 0
        fun dismissed(token: Long) {
            if (v.dismissPrimary(token) && p.returnedFromStorage()) {
                reads++
                if (p.completeCheck()) { assertEquals(SetupSpace(100, 200, 400, 500), p.space(500)); confirmations++ }
            }
        }
        dismissed(old); assertEquals(0, reads); assertEquals(0, confirmations)
        dismissed(current); dismissed(current); assertEquals(1, reads); assertEquals(1, confirmations)
    }
    @Test fun cancellingStorageReturnsSameChosenItemsWithFreshStillInsufficientSpace() {
        val plan = SetupPlan.Install(listOf(SetupItem("r", "r", "1", 100)), listOf(SetupItem("o", "o", "2", 50)))
        val p = SetupStorageReturn(plan, setOf("o")); val v = StorageReturnVisit(); p.openStorage()
        assertTrue(v.dismissPrimary(v.replacePrimary()!!)); assertTrue(p.returnedFromStorage()); assertTrue(p.completeCheck())
        assertSame(plan, p.plan); assertEquals(setOf("o"), p.chosen)
        assertEquals(SetupSpace(150, 200, 600, 10), p.space(10)); assertFalse(p.returnedFromStorage())
    }
}
