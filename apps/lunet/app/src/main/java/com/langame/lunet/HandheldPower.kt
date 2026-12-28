package com.langame.lunet

/** Observed stock Settings.System keys. A firmware may still refuse normal app access.
 * https://github.com/stormpanda/better-dual-screen-assistant/tree/main/docs/devices
 * https://github.com/xXJSONDeruloXx/steam-android-runtime-research/tree/main/tools/retroid-pocket-nova
 * https://github.com/bseleng/nova-dock/blob/main/src/local/nova/dock/Profile.java
 */
internal object HandheldPower {
    val performanceModes = mapOf(
        0 to R.string.controls_standard,
        1 to R.string.controls_performance,
        2 to R.string.controls_high_performance,
    )
    val fanModes = mapOf(
        0 to R.string.controls_off,
        1 to R.string.controls_fan_quiet,
        4 to R.string.controls_fan_smart,
        5 to R.string.controls_fan_sport,
        6 to R.string.action_custom,
    )

    enum class Profile(val label: String, val vendor: String, val settingsPackage: String?, val undoPrefix: String) {
        // Preserve existing Thor undo keys. A transferred backup must not affect another model.
        Thor("AYN Thor", "AYN", "com.odin.settings", ""),
        Duo("Retroid Pocket Duo", "Retroid", "com.rp.settings", "duo."),
        Nova("Retroid Pocket Nova", "Retroid", null, "nova.");

        fun accepts(modes: Modes): Boolean {
            if (modes.performance !in performanceModes || modes.fan !in fanModes) return false
            if (this == Thor) return modes.performance != 2 || modes.fan != 0
            // Restrict both Retroid units to the documented Nova combinations.
            return when (modes.performance) {
                0 -> true
                1 -> modes.fan != 0
                else -> modes.fan in 4..6
            }
        }
    }

    fun profile(manufacturer: String, model: String, device: String): Profile? = when {
        (manufacturer.equals("AYN", true) || manufacturer.equals("Odin", true)) &&
            model.equals(Profile.Thor.label, true) && device.equals("kalama", true) -> Profile.Thor
        manufacturer.equals("Moorechip", true) && model.equals(Profile.Duo.label, true) &&
            device.equals("sun", true) -> Profile.Duo
        manufacturer.equals("Moorechip", true) && model.equals(Profile.Nova.label, true) &&
            device.equals("kalama", true) -> Profile.Nova
        else -> null
    }

    data class Modes(val performance: Int, val fan: Int) {
        val label: String get() = uiText(R.string.controls_mode_label,
            uiText(performanceModes.getValue(performance)), uiText(fanModes.getValue(fan)))
    }

    /** The OS and the local undo record are separate. Never create an absent OEM key. */
    interface Device {
        val profile: Profile?
        fun canWrite(): Boolean
        fun current(): Modes?
        fun original(): Modes?
        fun saveOriginal(value: Modes?): Boolean
        fun writePerformance(mode: Int): Boolean
        fun writeFan(mode: Int): Boolean
    }

    data class Snapshot(val profile: Profile, val current: Modes, val original: Modes?, val canWrite: Boolean)
    class Rejected(message: String) : IllegalStateException(message)

    fun read(device: Device): Snapshot {
        val profile = device.profile ?: throw Rejected(uiText(R.string.controls_modes_unknown))
        val current = device.current()?.takeIf(profile::accepts)
            ?: throw Rejected(uiText(R.string.controls_modes_unsupported, profile.vendor))
        val original = device.original()
        if (original != null && !profile.accepts(original)) throw Rejected(uiText(R.string.controls_original_unknown))
        return Snapshot(profile, current, original, device.canWrite())
    }

    /** Called only after a user choice. Recheck permission and the exact state before each write.
     * Keep the previous pair across partial restore, process death or firmware rejection. */
    fun apply(device: Device, shown: Snapshot, target: Modes) {
        val live = read(device)
        if (shown != live) throw Rejected(uiText(R.string.controls_modes_changed))
        if (!live.canWrite) throw Rejected(uiText(R.string.controls_permission_required))
        if (!live.profile.accepts(target)) throw Rejected(uiText(R.string.controls_modes_incompatible))
        val original = live.original ?: live.current
        if (target.fan == 6 && live.current.fan != 6 && target != original) {
            throw Rejected(uiText(R.string.controls_fan_vendor_settings, live.profile.vendor))
        }
        if (live.current != target && !device.saveOriginal(original)) {
            throw Rejected(uiText(R.string.controls_original_save_failed))
        }
        var expected = live.current
        fun step(next: Modes) {
            if (next == expected) return
            if (!live.profile.accepts(next) || device.profile != live.profile ||
                !device.canWrite() || device.current() != expected) {
                throw Rejected(uiText(R.string.controls_modes_changed_refresh))
            }
            val written = if (next.fan != expected.fan) device.writeFan(next.fan)
                else device.writePerformance(next.performance)
            if (!written || device.current() != next) {
                throw Rejected(uiText(R.string.controls_update_unconfirmed))
            }
            expected = next
        }
        // Reduce performance before lowering cooling, increase cooling first on the way up.
        // Never change fan_speed, including on restoration of a custom preset.
        if (target.performance < expected.performance) step(expected.copy(performance = target.performance))
        else step(expected.copy(fan = target.fan))
        step(target)
        if (target == original && !device.saveOriginal(null)) {
            throw Rejected(uiText(R.string.controls_original_clear_failed))
        }
    }
}
