package com.langame.lunet

/** The Xbox positions are the canonical Rust defaults. Genre presets move existing controls only. */
internal enum class PadProfilePreset(private val labelRes: Int, private val descriptionRes: Int) {
    XBOX(R.string.controls_preset_xbox, R.string.controls_preset_xbox_hint),
    ACTION(R.string.controls_preset_action, R.string.controls_preset_action_hint),
    FIGHTING(R.string.controls_preset_fighting, R.string.controls_preset_fighting_hint),
    RACING(R.string.controls_preset_racing, R.string.controls_preset_racing_hint),
    SHOOTER(R.string.controls_preset_shooter, R.string.controls_preset_shooter_hint);

    val label: String get() = uiText(labelRes)
    val description: String get() = uiText(descriptionRes)

    /** Sizes are fractions of the short edge. Keep button rows separate on narrower displays. */
    fun placements(controls: List<PadControl>, aspect: Float): Map<String, PadPlacement> {
        val scale = (aspect.coerceAtLeast(1f) * 9f / 16f).coerceAtMost(1f)
        val layout = mutableMapOf<String, PadPlacement>()
        fun put(id: String, x: Float, y: Float, size: Float) {
            layout[id] = PadPlacement(x, y, (size * scale).coerceAtLeast(ScreenPadLayout.MIN_SIZE))
        }
        fun dpad(x: Float, y: Float, radius: Float) {
            val dy = radius * scale
            val dx = dy / aspect.coerceAtLeast(1f)
            val size = radius * 0.95f
            put("DPAD_UP", x, y - dy, size)
            put("DPAD_DOWN", x, y + dy, size)
            put("DPAD_LEFT", x - dx, y, size)
            put("DPAD_RIGHT", x + dx, y, size)
        }

        put("LSTICK", 0.118f, 0.64f, 0.30f)
        dpad(0.317f, 0.758f, 0.112f)
        put("L1", 0.099f, 0.16f, 0.13f)
        put("L2", 0.214f, 0.16f, 0.13f)
        put("R1", 0.901f, 0.16f, 0.13f)
        put("R2", 0.786f, 0.16f, 0.13f)
        put("SELECT", 0.441f, 0.89f, 0.10f)
        put("START", 0.559f, 0.89f, 0.10f)
        put("THUMBL", 0.121f, 0.9f, 0.11f)
        put("THUMBR", 0.884f, 0.912f, 0.11f)
        put(ScreenPadLayout.MENU_ID, 0.5f, 0.22f, 0.12f)
        when (this) {
            XBOX -> return emptyMap()
            ACTION -> {
                put("RSTICK", 0.693f, 0.801f, 0.246f)
                put("A", 0.855f, 0.716f, 0.181f)
                put("B", 0.928f, 0.546f, 0.15f)
                put("X", 0.777f, 0.535f, 0.163f)
                put("Y", 0.855f, 0.375f, 0.144f)
            }
            FIGHTING -> {
                dpad(0.145f, 0.677f, 0.14f)
                put("LSTICK", 0.335f, 0.657f, 0.229f)
                put("THUMBL", 0.319f, 0.884f, 0.105f)
                put("RSTICK", 0.562f, 0.638f, 0.213f)
                put("THUMBR", 0.77f, 0.919f, 0.105f)
                put("X", 0.697f, 0.555f, 0.158f)
                put("Y", 0.805f, 0.527f, 0.158f)
                put("R1", 0.912f, 0.511f, 0.158f)
                put("A", 0.697f, 0.746f, 0.158f)
                put("B", 0.805f, 0.718f, 0.158f)
                put("R2", 0.912f, 0.702f, 0.158f)
            }
            RACING -> {
                put("LSTICK", 0.16f, 0.611f, 0.378f)
                dpad(0.373f, 0.614f, 0.102f)
                put("THUMBL", 0.147f, 0.912f, 0.111f)
                put("RSTICK", 0.592f, 0.54f, 0.209f)
                put("THUMBR", 0.589f, 0.727f, 0.105f)
                put("L1", 0.155f, 0.137f, 0.13f)
                put("R1", 0.829f, 0.137f, 0.13f)
                put("L2", 0.708f, 0.819f, 0.198f)
                put("R2", 0.89f, 0.766f, 0.23f)
                put("X", 0.757f, 0.417f, 0.127f)
                put("Y", 0.839f, 0.309f, 0.127f)
                put("B", 0.92f, 0.417f, 0.127f)
                put("A", 0.839f, 0.539f, 0.137f)
            }
            SHOOTER -> {
                put("RSTICK", 0.765f, 0.703f, 0.326f)
                put("THUMBR", 0.872f, 0.93f, 0.108f)
                put("L2", 0.111f, 0.155f, 0.182f)
                put("R2", 0.876f, 0.155f, 0.182f)
                put("L1", 0.249f, 0.155f, 0.128f)
                put("R1", 0.726f, 0.155f, 0.128f)
                put("A", 0.918f, 0.789f, 0.134f)
                put("B", 0.924f, 0.591f, 0.123f)
                put("X", 0.84f, 0.426f, 0.123f)
                put("Y", 0.739f, 0.354f, 0.123f)
            }
        }
        return controls.associate { c -> c.id to (layout[c.id] ?: PadPlacement(c.x, c.y, c.size)) }
    }
}
