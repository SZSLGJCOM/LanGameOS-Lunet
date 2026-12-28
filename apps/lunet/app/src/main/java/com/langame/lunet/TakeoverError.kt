package com.langame.lunet

/** A recovery button carries everything its click handler needs. */
internal sealed class SessionRecovery(private val text: () -> String) {
    val label: String get() = text()

    data object Retry : SessionRecovery({ HomeUiText.takeoverRetry })
    data object ImportImage : SessionRecovery({ HomeUiText.importSteamImage })
    data object Components : SessionRecovery({ HomeUiText.needComponentsTitle })
    data class Repair(val triage: Triage, val context: RepairContext) : SessionRecovery({ HomeUiText.takeoverTryRepair })
}

internal data class TakeoverError(
    val title: String,
    val body: String,
    val recovery: SessionRecovery? = null,
    /** The explanation already mentions opening the game in Steam. */
    val steamClient: Boolean = false,
) {
    val message: String get() = "$title\n$body"

    companion object {
        val missingImage get() = TakeoverError(
            HomeUiText.takeoverErrorTitle, HomeUiText.steamImageMissing, SessionRecovery.ImportImage,
        )

        val missingComponents get() = TakeoverError(
            HomeUiText.takeoverErrorTitle, uiText(R.string.diag_components_missing), SessionRecovery.Components,
        )

        /** These codes also end an already visible session, even without a fallback token. */
        fun specific(failure: GuestLaunchStatus.Failure?): TakeoverError? = when (failure?.code) {
            GuestLaunchStatus.STEAM_PRESENT_UNAVAILABLE ->
                TakeoverError(HomeUiText.takeoverSteamNoFullscreen, HomeUiText.takeoverSteamNoFullscreenBody, SessionRecovery.Retry)
            TitleShadowing.LAUNCH_ERROR ->
                TakeoverError(HomeUiText.takeoverTitleShadowed, HomeUiText.takeoverTitleShadowedBody)
            GuestLaunchStatus.STEAM_CLIENT_CRASHED ->
                TakeoverError(HomeUiText.takeoverSteamCrashed, HomeUiText.takeoverSteamCrashedBody, SessionRecovery.Retry)
            GuestLaunchStatus.STEAMWORKS_BRIDGE_MISSING ->
                TakeoverError(HomeUiText.takeoverSteamworksBridge, HomeUiText.takeoverSteamworksBridgeBody, steamClient = true)
            GuestLaunchStatus.REPEATED_STEAM_DIRECT_EXIT ->
                TakeoverError(uiText(R.string.diag_direct_paused), uiText(R.string.diag_direct_paused_hint))
            GuestLaunchStatus.GAME_VOLUME_UNAVAILABLE ->
                TakeoverError(HomeUiText.takeoverGameVolume, HomeUiText.takeoverGameVolumeBody, SessionRecovery.Retry)
            GuestLaunchStatus.LIBRARY_DIR_NOT_ALLOWED ->
                TakeoverError(HomeUiText.takeoverLibraryDir, HomeUiText.takeoverLibraryDirBody)
            else -> null
        }

        fun launch(
            failure: GuestLaunchStatus.Failure?,
            context: RepairContext,
            fallback: GuestLaunchStatus.Fallback? = null,
        ): TakeoverError {
            specific(failure)?.let { return it }

            val triage = failure?.let(DiagnosticTriage::failure)
            val detail = fallback?.detail ?: failure?.detail.orEmpty()
            val kind = fallback?.kind
            if ("internal_panic:" in detail) {
                return TakeoverError(uiText(R.string.diag_lunet_issue), uiText(R.string.diag_report_if_repeated), SessionRecovery.Retry)
            }
            if ("game_crashed" in detail) {
                return TakeoverError(uiText(R.string.diag_game_exited), uiText(R.string.diag_report_if_repeated), SessionRecovery.Retry)
            }

            val recovery = when {
                triage != null && SelfRepairPlan.ladder(triage, context).isNotEmpty() -> SessionRecovery.Repair(triage, context)
                triage?.action == TriageAction.Retry || kind == "NoFrame" || kind == "PresentationLost" -> SessionRecovery.Retry
                triage?.action == TriageAction.OpenComponents || triage == null -> SessionRecovery.Components
                else -> null
            }
            val body = when {
                kind == "NoFrame" || kind == "PresentationLost" ->
                    uiText(R.string.diag_no_picture)
                kind == "SteamMissing" -> uiText(R.string.diag_steam_required)
                kind == "ComponentsInvalid" || failure?.code == "components_invalid" -> componentMessage(detail)
                triage?.kind == TriageKind.Space -> uiText(R.string.diag_storage_full)
                triage != null && triage.kind != TriageKind.Unknown -> triage.reason
                else -> uiText(R.string.diag_check_runtime)
            }
            return TakeoverError(HomeUiText.takeoverErrorTitle, body, recovery, steamClient = failure?.code == "steam_client_required")
        }

        private fun componentMessage(detail: String): String {
            val text = detail.lowercase()
            // An unrecognized catalog key lists all valid slots, including Steam images.
            return when {
                "unknown variant" in text || "expected one of" in text ->
                    uiText(R.string.diag_catalog_unavailable)
                "rootfssteam" in text || "rootfs-steamos" in text || "rootfs_steamos" in text ||
                    ("steam" in text && ("rootfs" in text || "bundle" in text)) ->
                    uiText(R.string.diag_steam_image_incomplete)
                "digest" in text -> uiText(R.string.diag_digest_mismatch)
                "rootfs" in text || "bundle" in text -> uiText(R.string.diag_image_incomplete)
                else -> uiText(R.string.diag_version_mismatch)
            }
        }
    }
}
