package com.langame.lunet

import android.view.KeyEvent
import java.util.Base64
import java.util.zip.CRC32

internal enum class PadSkin(private val labelRes: Int) {
    XBOX(R.string.controls_skin_xbox), MONO(R.string.controls_skin_mono), ARCADE(R.string.controls_skin_arcade);

    val label: String get() = uiText(labelRes)
}

/** A single key or pointer button. Imported profiles cannot carry arbitrary scan codes or scripts. */
internal data class PadBinding(
    private val keyName: String = "",
    val key: RemoteKey? = null,
    val mouse: Int? = null,
    private val labelRes: Int? = null,
) {
    val label: String get() = labelRes?.let(::uiText) ?: keyName

    init {
        require((key != null && mouse == null) || (key == null && (mouse == 0 || mouse == 1)))
    }

    companion object {
        private val keyboardBindings = buildMap {
            fun addKey(code: Int, name: String) {
                put(code, PadBinding(name, key = requireNotNull(remoteKey(code))))
            }
            val space = KeyEvent.KEYCODE_SPACE
            put(space, PadBinding(key = requireNotNull(remoteKey(space)), labelRes = R.string.controls_space))
            addKey(KeyEvent.KEYCODE_ENTER, "Enter")
            addKey(KeyEvent.KEYCODE_ESCAPE, "Esc")
            addKey(KeyEvent.KEYCODE_TAB, "Tab")
            addKey(KeyEvent.KEYCODE_SHIFT_LEFT, "Shift")
            addKey(KeyEvent.KEYCODE_CTRL_LEFT, "Ctrl")
            addKey(KeyEvent.KEYCODE_DPAD_UP, "↑")
            addKey(KeyEvent.KEYCODE_DPAD_DOWN, "↓")
            addKey(KeyEvent.KEYCODE_DPAD_LEFT, "←")
            addKey(KeyEvent.KEYCODE_DPAD_RIGHT, "→")
            for (char in 'A'..'Z') addKey(KeyEvent.KEYCODE_A + (char - 'A'), char.toString())
            for (char in '0'..'9') addKey(KeyEvent.KEYCODE_0 + (char - '0'), char.toString())
        }

        private val buttons = listOf(
            PadBinding(mouse = 0, labelRes = R.string.controls_left_click),
            PadBinding(mouse = 1, labelRes = R.string.controls_right_click),
        )
        fun keyboard(code: Int): PadBinding = keyboardBindings.getValue(code)
        fun mouse(button: Int): PadBinding = buttons[button]

        val characters = keyboardBindings.filterKeys {
            it in KeyEvent.KEYCODE_A..KeyEvent.KEYCODE_Z || it in KeyEvent.KEYCODE_0..KeyEvent.KEYCODE_9
        }.values
        val common = buttons + keyboardBindings.values.filterNot { it in characters }

        // Stable wire names are independent of the translated labels.
        val targets = buildMap {
            buttons.forEachIndexed { index, binding -> put("M$index", binding) }
            keyboardBindings.forEach { (code, binding) -> put("K$code", binding) }
        }
    }
}

/** Indexed by the Android gamepad key *after* the game's button swaps. */
internal data class PadProfile(
    val skin: PadSkin = PadSkin.MONO,
    val bindings: Map<Int, PadBinding> = emptyMap(),
    val leftWasd: Boolean = false,
    val rightMouse: Boolean = false,
    val allowPointer: Boolean = true,
) {
    val hasMapping: Boolean get() = leftWasd || rightMouse || bindings.isNotEmpty()

    fun clearMapping() = copy(bindings = emptyMap(), leftWasd = false, rightMouse = false)

    fun keyboardExample() = copy(
        bindings = mapOf(
            KeyEvent.KEYCODE_BUTTON_A to PadBinding.keyboard(KeyEvent.KEYCODE_SPACE),
            KeyEvent.KEYCODE_BUTTON_B to PadBinding.keyboard(KeyEvent.KEYCODE_C),
            KeyEvent.KEYCODE_BUTTON_X to PadBinding.keyboard(KeyEvent.KEYCODE_R),
            KeyEvent.KEYCODE_BUTTON_Y to PadBinding.keyboard(KeyEvent.KEYCODE_E),
            KeyEvent.KEYCODE_BUTTON_L1 to PadBinding.keyboard(KeyEvent.KEYCODE_Q),
            KeyEvent.KEYCODE_BUTTON_R1 to PadBinding.keyboard(KeyEvent.KEYCODE_F),
            KeyEvent.KEYCODE_BUTTON_L2 to PadBinding.mouse(1),
            KeyEvent.KEYCODE_BUTTON_R2 to PadBinding.mouse(0),
            KeyEvent.KEYCODE_BUTTON_THUMBL to PadBinding.keyboard(KeyEvent.KEYCODE_SHIFT_LEFT),
            KeyEvent.KEYCODE_BUTTON_THUMBR to PadBinding.keyboard(KeyEvent.KEYCODE_CTRL_LEFT),
            KeyEvent.KEYCODE_BUTTON_START to PadBinding.keyboard(KeyEvent.KEYCODE_ESCAPE),
            KeyEvent.KEYCODE_BUTTON_SELECT to PadBinding.keyboard(KeyEvent.KEYCODE_TAB),
            KeyEvent.KEYCODE_DPAD_UP to PadBinding.keyboard(KeyEvent.KEYCODE_DPAD_UP),
            KeyEvent.KEYCODE_DPAD_DOWN to PadBinding.keyboard(KeyEvent.KEYCODE_DPAD_DOWN),
            KeyEvent.KEYCODE_DPAD_LEFT to PadBinding.keyboard(KeyEvent.KEYCODE_DPAD_LEFT),
            KeyEvent.KEYCODE_DPAD_RIGHT to PadBinding.keyboard(KeyEvent.KEYCODE_DPAD_RIGHT),
        ),
        leftWasd = true,
        rightMouse = true,
    )

    companion object {
        /** Hide the overlay for touch. The sequel has its own gamepad focus navigation. */
        fun gameDefault(key: String, source: String, customized: Boolean): PadProfile? {
            if (source != "builtIn" || customized) return null
            if (key == "game:4148240") return PadProfile()
            if (key != "game:3478050") return null
            return PadProfile(
                bindings = mapOf(
                    KeyEvent.KEYCODE_BUTTON_A to PadBinding.mouse(0),
                    KeyEvent.KEYCODE_BUTTON_B to PadBinding.mouse(1),
                ),
                rightMouse = true,
            )
        }

        val sources = linkedMapOf(
            KeyEvent.KEYCODE_BUTTON_A to "A", KeyEvent.KEYCODE_BUTTON_B to "B",
            KeyEvent.KEYCODE_BUTTON_X to "X", KeyEvent.KEYCODE_BUTTON_Y to "Y",
            KeyEvent.KEYCODE_BUTTON_L1 to "LB", KeyEvent.KEYCODE_BUTTON_R1 to "RB",
            KeyEvent.KEYCODE_BUTTON_L2 to "LT", KeyEvent.KEYCODE_BUTTON_R2 to "RT",
            KeyEvent.KEYCODE_BUTTON_THUMBL to "L3", KeyEvent.KEYCODE_BUTTON_THUMBR to "R3",
            KeyEvent.KEYCODE_BUTTON_SELECT to "Select", KeyEvent.KEYCODE_BUTTON_START to "Start",
            KeyEvent.KEYCODE_DPAD_UP to "↑", KeyEvent.KEYCODE_DPAD_DOWN to "↓",
            KeyEvent.KEYCODE_DPAD_LEFT to "←", KeyEvent.KEYCODE_DPAD_RIGHT to "→",
        )
    }
}

internal data class PadProfileImport(
    val profile: PadProfile,
    val placements: Map<String, PadPlacement>,
    val opacity: Double,
)

/**
 * Local settings and portable codes use the same bounded mapping section. A code contains only
 * that section, opacity and placements for controls already in the receiving layout. It never
 * includes the title id, filenames, input history, game metadata or Steam account information.
 */
internal object PadProfileCodec {
    const val MAX_LENGTH = 4096
    private const val PREFIX = "LUNET-PAD-1."
    private val idPattern = Regex("[A-Za-z0-9_]{1,32}")

    fun settings(profile: PadProfile): String {
        val flags = listOf(profile.leftWasd, profile.rightMouse, profile.allowPointer)
            .joinToString("") { if (it) "1" else "0" }
        val mappings = profile.bindings.toSortedMap().entries.joinToString(",") { (source, target) ->
            require(source in PadProfile.sources)
            val name = PadBinding.targets.entries.single { it.value == target }.key
            "$source=$name"
        }
        return "1|${profile.skin.name}|$flags|$mappings"
    }

    fun readSettings(value: String): PadProfile {
        require(value.length <= 256)
        val parts = value.split('|')
        require(parts.size == 4 && parts[0] == "1")
        val skin = PadSkin.valueOf(parts[1])
        val flags = parts[2]
        require(flags.length == 3 && flags.all { it == '0' || it == '1' })
        val bindings = mutableMapOf<Int, PadBinding>()
        if (parts[3].isNotEmpty()) for (pair in parts[3].split(',')) {
            val id = pair.substringBefore('=').toInt()
            require(id in PadProfile.sources && id !in bindings)
            bindings[id] = requireNotNull(PadBinding.targets[pair.substringAfter('=', "")])
        }
        return PadProfile(skin, bindings, flags[0] == '1', flags[1] == '1', flags[2] == '1')
    }

    private fun signature(c: PadControl) = when (c.kind) {
        PadKind.Button -> "B${c.keyCode}"
        PadKind.Stick -> "S${c.axisX},${c.axisY}"
        PadKind.Menu -> "M"
    }

    private fun checksum(bytes: ByteArray) = CRC32().apply { update(bytes) }.value.toString(16)

    fun share(profile: PadProfile, controls: List<PadControl>, opacity: Double): String {
        require(controls.size in 1..24 && opacity in 0.1..1.0)
        val layout = controls.sortedBy { it.id }.joinToString(";") { c ->
            require(idPattern.matches(c.id))
            "${c.id}:${signature(c)}:${c.x},${c.y},${c.size}"
        }
        val bytes = "${settings(profile)}#$opacity#$layout".toByteArray()
        val payload = Base64.getUrlEncoder().withoutPadding().encodeToString(bytes)
        return "$PREFIX$payload.${checksum(bytes)}"
    }

    fun readShare(code: String, controls: List<PadControl>): PadProfileImport {
        require(code.length <= MAX_LENGTH && code.startsWith(PREFIX))
        val payload = code.removePrefix(PREFIX)
        val bytes = Base64.getUrlDecoder().decode(payload.substringBefore('.'))
        require(checksum(bytes) == payload.substringAfter('.', ""))
        val parts = bytes.toString(Charsets.UTF_8).split('#')
        require(parts.size == 3)
        val profile = readSettings(parts[0])
        val opacity = parts[1].toDouble()
        require(opacity in 0.1..1.0)
        val expected = controls.associateBy { it.id }
        val layout = parts[2].split(';')
        require(layout.size in 1..24 && layout.size == expected.size)
        val placements = mutableMapOf<String, PadPlacement>()
        for (entry in layout) {
            val fields = entry.split(':')
            require(fields.size == 3)
            val id = fields[0]
            require(idPattern.matches(id) && id !in placements)
            val control = requireNotNull(expected[id])
            require(fields[1] == signature(control))
            val coords = fields[2].split(',')
            require(coords.size == 3)
            val (x, y, size) = coords.map(String::toFloat)
            require(x in 0f..1f && y in 0f..1f && size in ScreenPadLayout.PROFILE_MIN_SIZE..ScreenPadLayout.MAX_SIZE)
            placements[id] = PadPlacement(x, y, size)
        }
        return PadProfileImport(profile, placements, opacity)
    }
}
