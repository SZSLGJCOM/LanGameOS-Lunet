package com.langame.lunet

import java.security.SecureRandom

// The original CPS-1 game accepts coins during its boot screens, but only
// starts a two-player match from the title screen with two credits.
internal val ArcadeGame.sf2StartHint: Boolean
    get() = board == "Capcom CPS-1" && title == "Street Fighter II"

/** Host only. Older workers have no eighth metric, and an unknown reason leaves the seat open. */
internal fun arcadeOpenSeatHint(metrics: LongArray): Int = when (metrics.getOrNull(7)) {
    1L -> R.string.arcade_lan_join_wrong_code
    2L -> R.string.arcade_lan_join_wrong_game
    3L -> R.string.arcade_lan_join_wrong_firmware
    4L -> R.string.arcade_lan_join_wrong_state
    5L -> R.string.arcade_lan_join_interrupted
    6L -> R.string.arcade_lan_guest_left
    else -> R.string.arcade_lan_wait
}

/** One invitation for this launch. Never store it in the arcade index or a recent game. */
internal class ArcadeLan(val hosting: Boolean, val address: String, val code: String) {
    init {
        require(validAddress(address) && validCode(code))
    }

    companion object {
        fun newCode(): String = SecureRandom().nextInt(1_000_000).toString().padStart(6, '0')

        fun validCode(code: String) = code.length == 6 && code.all { it in '0'..'9' }

        fun validAddress(address: String) = isLanIpv4(address)
    }
}
