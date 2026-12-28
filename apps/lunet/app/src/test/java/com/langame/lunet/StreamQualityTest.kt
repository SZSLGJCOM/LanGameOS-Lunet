package com.langame.lunet

import org.junit.Assert.*
import org.junit.Test

class StreamQualityTest {
    @Test fun newDefaultsAndPreviouslySavedSettings() {
        assertEquals(StreamCheck.Limits(2560, 1440, 60, 40_000_000), StreamQuality.saved(-1, -1, -1).limits(null))
        assertTrue(StreamQuality.saved(-1, -1, -1).preferQuality)
        assertEquals(StreamCheck.Limits(1920, 1080, 30, 20_000_000), StreamQuality.saved(1, 30, 20).limits(null))
        assertEquals(StreamCheck.Limits(640, 360, 60, 10_000_000), StreamQuality.saved(4, 60, 10).limits(null))
        assertEquals(960 to 540, StreamQuality.saved(5, 90, 150).size)
        assertEquals(StreamQuality.default, StreamQuality.saved(9, -3, 0))
    }

    @Test fun everyPresetSurvivesReloadWithItsPriority() {
        val choices = StreamQuality.presets.associate { (name, preset) ->
            val quality = StreamQuality.saved(preset.resolutionIndex, preset.fps, preset.mbps)
            name to (quality.limits(null) to quality.preferQuality)
        }
        assertEquals(mapOf(
            "流畅" to (StreamCheck.Limits(1280, 720, 60, 12_000_000) to false),
            "均衡" to (StreamCheck.Limits(1920, 1080, 60, 24_000_000) to false),
            "清晰" to (StreamCheck.Limits(2560, 1440, 60, 40_000_000) to true),
            "高刷" to (StreamCheck.Limits(1920, 1080, 120, 40_000_000) to false),
            "超清" to (StreamCheck.Limits(3840, 2160, 60, 80_000_000) to true),
        ), choices)
    }

    @Test fun trialOnlyLowersLimitsAndRestoresWithoutRoundingToAPreset() {
        val quality = StreamQuality.saved(2, 60, 24)
        val trial = StreamCheck.Limits(1920, 1080, 120, 12_800_000)
        assertEquals(StreamCheck.Limits(1920, 1080, 60, 12_800_000), quality.limits(trial))
        assertEquals(StreamCheck.Limits(2560, 1440, 30, 24_000_000),
            quality.limits(StreamCheck.Limits(3840, 2160, 30, 80_000_000)))
        assertEquals(StreamCheck.Limits(2560, 1440, 60, 24_000_000), quality.limits(null))
    }

    @Test fun automaticChoicePreservesHardwareFallbacksWithoutForcingSoftwareAv1() {
        val av1 = ReceiverMode(2560, 1440, 60, "av1", SDR_PROFILE, false)
        val hevc = ReceiverMode(1920, 1080, 60, "h265", SDR_PROFILE, true)
        val avc = hevc.copy(codec = "h264")
        val hdr = av1.copy(profile = HDR_PROFILE)
        val modes = listOf(av1, hevc, avc, hdr)
        assertEquals(listOf(hevc, avc), selectPlaybackFormats(modes, "auto", "auto"))
        assertEquals(listOf(av1), selectPlaybackFormats(modes, "av1", "sdr"))
        assertEquals(listOf(hdr), selectPlaybackFormats(modes, "auto", "hdr"))
        assertTrue(selectPlaybackFormats(modes, "h264", "hdr").isEmpty())
        assertEquals(listOf(av1, hdr), selectPlaybackFormats(listOf(av1, hdr), "auto", "auto"))
    }

    @Test fun smallerCandidatesRespectDesktopAspectAndBothEndsLimits() {
        val desktop = VideoTarget("video/avc", 2560, 1600, 120, 1)
        val laptop = receiverVideoCandidates(1920, 1080, 60, desktop)
        assertTrue(Triple(1728, 1080, 60) in laptop)
        assertFalse(Triple(1920, 1080, 60) in laptop)
        val wide = receiverVideoCandidates(1920, 1080, 60, desktop.copy(width = 3440, height = 1440))
        assertTrue(Triple(1920, 802, 60) in wide)
        assertTrue(wide.all { (w, h, fps) -> w <= 1920 && h <= 1080 && w % 2 == 0 && h % 2 == 0 && fps <= 60 })
        val exact = desktop.copy(width = 1366, height = 768, numerator = 57)
        val choices = receiverVideoCandidates(3840, 2160, 120, exact)
        assertEquals(Triple(1366, 768, 57), choices.first())
        assertTrue(Triple(1366, 768, 30) in choices)
        assertEquals(choices.distinct(), choices)
    }
}
