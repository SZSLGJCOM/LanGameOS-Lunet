package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class RuntimePerformanceTest {
    private val line = "id=8 route=Local first_present=1 running frames=180 dmabuf=172 replaced=4 " +
        "path=direct guest_commits=166 guest_commit_fps=58.90 low1_fps=48.4"

    @Test fun onlyNumericPerfFieldsArePrintedAndRatesRemainRates() {
        val fg = " fg_active=1 fg_base=58.2 fg_real_disp=57.3 fg_synth_disp=49.6 fg_late=7 " +
            "app=private guest=/files/games/my-game"
        assertEquals("lunet-perf handle=8 frames=180 replaced=4 guest_commits=166 " +
            "fg_active=1 fg_real_disp=57.3 fg_synth_disp=49.6 fg_late=7",
            RuntimePerformance.line(8, line + fg))
        assertEquals("lunet-perf handle=8 frames=180 replaced=4 guest_commits=166",
            RuntimePerformance.line(8, line + "\nfilename fg_active=1"))
    }

    @Test fun transferCountersExcludeFreeFormReasons() {
        val counts = "copy_total=124 copy_direct=95 copy_gpu_blit=14 copy_cpu=4 copy_unknown=11 " +
            "copy_synth=33 thermal_limited=1"
        assertEquals(
            "lunet-perf handle=8 frames=180 replaced=4 guest_commits=166 $counts",
            RuntimePerformance.line(8, "$line $counts copy_reason=driver/file hexp_end=unavailable"),
        )
        assertNull(RuntimePerformance.line(8, "$line copy_gpu_blit=-3"))
        assertNull(RuntimePerformance.line(8, "$line thermal_limited=2"))
    }

    @Test fun staleAndMalformedMeasurementsCannotBecomeZeroSamples() {
        assertNull(RuntimePerformance.line(0, line))
        assertNull(RuntimePerformance.line(8, "launch_error=bad\n$line"))
        assertNull(RuntimePerformance.line(8, "running frames=0 replaced=2"))
        assertNull(RuntimePerformance.line(8, "$line guest_commits=500"))
        assertNull(RuntimePerformance.line(8, "$line fg_real_disp=NaN"))
        assertNull(RuntimePerformance.line(8, "$line fg_active=2"))
        assertNull(RuntimePerformance.line(8, "$line fg_late=123/private"))
    }
}
