package com.langame.lunet

/**
 * One payload the first-run setup downloads and installs (Rust `status.setup.<profile>.install`
 * or `.optional`). [downloaded] bytes are already in its resumable part file.
 */
internal data class SetupItem(
    val slot: String,
    val id: String,
    val version: String,
    val size: Long,
    val downloaded: Long = 0,
    val abi: String = "",
) {
    /** Bytes still to fetch. */
    val remaining: Long get() = (size - downloaded).coerceAtLeast(0)
}

/** A required slot that cannot be filled, with Rust's reason code (`noCandidate` / `noSource`). */
internal data class SetupBlock(val slot: String, val reason: String)

/**
 * What the first-run setup does for one session type. Decided only from the Rust `status` reply
 * (readiness, whether a catalog is configured, and the per-profile `setup` plan); the app never
 * picks components or download locations itself.
 */
internal sealed interface SetupPlan {
    data object Ready : SetupPlan
    data object Unsupported : SetupPlan
    data object NoCatalog : SetupPlan
    data class Blocked(val blocks: List<SetupBlock>) : SetupPlan
    /** [items] are required; [optional] can be added by the user before the download starts. */
    data class Install(val items: List<SetupItem>, val optional: List<SetupItem> = emptyList()) : SetupPlan {
        /**
         * Optional components an earlier, interrupted run already started (bytes in their part
         * file): preselected, so reopening the setup after an app restart continues the same download.
         */
        val startedOptional: Set<String> get() = optional.filter { it.downloaded > 0 }.mapTo(LinkedHashSet()) { it.id }
    }

    companion object {
        fun decide(
            readiness: String,
            catalogConfigured: Boolean,
            items: List<SetupItem>,
            blocks: List<SetupBlock>,
            optional: List<SetupItem> = emptyList(),
        ): SetupPlan = when {
            readiness == "ready" -> Ready
            readiness == "unsupported" -> Unsupported
            !catalogConfigured -> NoCatalog
            // Never download part of what a session needs when the rest cannot be installed.
            blocks.isNotEmpty() || items.isEmpty() -> Blocked(blocks)
            else -> Install(items, optional)
        }
    }
}

/**
 * Storage a setup needs, from catalog sizes and bytes already downloaded, against [freeBytes]
 * (available bytes on the volume of the component store).
 *
 * - [downloadBytes]: still to fetch (sizes minus partial downloads).
 * - [installBytes]: exact peak while installing. Items go in order; the store hashes a private
 *   copy of a complete part before the part is dropped, so item i needs what was fetched up to
 *   and including it plus a second copy of itself (earlier parts became same-sized payloads).
 * - [requiredBytes]: also covers the first launch, which unpacks every payload into a tree next
 *   to the kept archive. The catalog has no unpacked size, so a tree is estimated at
 *   [UNPACK_FACTOR] times its archive (zstd-compressed tar of a Linux userland); the UI says
 *   this part is an estimate.
 */
internal data class SetupSpace(val downloadBytes: Long, val installBytes: Long, val requiredBytes: Long, val freeBytes: Long) {
    /** Missing for the exact download and install; the download does not start while > 0. */
    val installShortfall: Long get() = (installBytes - freeBytes).coerceAtLeast(0)

    /** Missing including the estimated unpack at first launch. */
    val shortfall: Long get() = (requiredBytes - freeBytes).coerceAtLeast(0)

    companion object {
        const val UNPACK_FACTOR = 3L

        fun of(items: List<SetupItem>, freeBytes: Long): SetupSpace {
            var fetched = 0L
            var peak = 0L
            var archives = 0L
            for (item in items) {
                fetched += item.remaining
                peak = maxOf(peak, fetched + item.size)
                archives += item.size
            }
            return SetupSpace(fetched, peak, maxOf(peak, fetched + UNPACK_FACTOR * archives), freeBytes)
        }
    }
}

/** Raised before any byte is fetched when the exact download-and-install space is missing. */
internal class NotEnoughSpace(val space: SetupSpace) : IllegalStateException("not enough space")
