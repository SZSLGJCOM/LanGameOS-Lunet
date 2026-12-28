package com.langame.lunet

/** Neutral gradients keep the artwork visible without sampling or recolouring the bitmap. */
internal object HomePalette {
    val backdrop = intArrayOf(LunetStyle.panel, 0xff202020.toInt(), 0xff353535.toInt(), LunetStyle.panel, LunetStyle.background)
    val rim = intArrayOf(LunetStyle.background, 0xff181818.toInt(), 0xff2c2c2c.toInt(), 0xdd606060.toInt(), 0x00606060)

    val side = shade(234, 212, 135, 27, 0)
    val edges = shade(235, 199, 0, 0, 146, 236)
    val launch = shade(255, 248, 226, 196, 56, 0)
    val title = shade(0, 158, 245)

    private fun shade(vararg opacity: Int) = IntArray(opacity.size) { i ->
        (LunetStyle.background and 0x00ffffff) or (opacity[i] shl 24)
    }
}
