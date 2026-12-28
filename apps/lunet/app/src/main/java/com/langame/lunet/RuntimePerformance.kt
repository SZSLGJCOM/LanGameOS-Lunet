package com.langame.lunet

/** Read-only dumpsys contract. Never expose the free-form part of a guest status line. */
internal object RuntimePerformance {
    private val counters = setOf(
        "frames", "guest_commits", "replaced", "fg_late",
        "copy_total", "copy_direct", "copy_gpu_blit", "copy_cpu", "copy_unknown", "copy_synth",
    )
    private val rates = setOf("fg_real_disp", "fg_synth_disp")
    private val digits = Regex("[0-9]{1,20}")
    private val rate = Regex("[0-9]{1,6}\\.[0-9]")
    private val running = Regex("(?:^| )running (?=frames=)")

    fun line(handle: Long, status: String): String? {
        if (handle <= 0) return null
        val line = status.substringBefore('\n')
        val start = running.find(line)?.range?.last ?: return null
        val values = linkedMapOf<String, String>()
        for (token in line.substring(start + 1).split(' ')) {
            val key = token.substringBefore('=')
            if (key == token) break
            val raw = token.substringAfter('=')
            val valid = when (key) {
                in counters -> digits.matches(raw) && raw.toULongOrNull() != null
                "fg_active", "thermal_limited" -> raw == "0" || raw == "1"
                in rates -> rate.matches(raw)
                else -> continue
            }
            if (!valid || values.put(key, raw) != null) return null
        }
        if (!values.keys.containsAll(listOf("frames", "guest_commits", "replaced"))) return null
        return "lunet-perf handle=$handle " + values.entries.joinToString(" ") { "${it.key}=${it.value}" }
    }
}
