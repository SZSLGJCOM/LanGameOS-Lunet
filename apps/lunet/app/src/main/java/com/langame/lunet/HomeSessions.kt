package com.langame.lunet

import android.app.Activity
import android.content.Intent

internal fun sessionLive(): Boolean = LinuxSessionService.currentHandle() != 0L

/** Builds Linux session intents after the home screen has resolved setup and session switching. */
internal class HomeSessions(
    private val activity: Activity,
    private val artwork: HomeArtwork,
    private val connect: () -> Unit,
    private val addHost: () -> Unit,
) {
    fun resume() {
        artwork.stop(HeroVideoStop.Takeover)
        // No guest-type extras: LinuxSessionActivity keeps the running session (reorder-to-front).
        activity.startActivity(Intent(activity, LinuxSessionActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_REORDER_TO_FRONT))
    }

    private inline fun startSession(start: () -> Unit): Boolean {
        artwork.stop(HeroVideoStop.Launch)
        return try {
            start()
            true
        } catch (failure: Exception) {
            showLaunchFailure(activity, failure)
            false
        }
    }

    fun launchTitle(row: TitleRow, epic: EpicClientAction?): Boolean = startSession {
        activity.startActivity(Intent(activity, LinuxSessionActivity::class.java)
            .putExtra(LinuxSessionActivity.EXTRA_TYPE, GuestSessionType.D3D11.code)
            .putExtra(LinuxSessionActivity.EXTRA_GAME_TITLE, row.title)
            .putExtra(LinuxSessionActivity.EXTRA_TITLE_SOURCE, row.source.id)
            .putExtra(LinuxSessionActivity.EXTRA_TITLE_DIR, row.libraryDir.absolutePath)
            .putExtra(LinuxSessionActivity.EXTRA_TITLE_INSTALL_DIR, row.installDir)
            .putExtra(LinuxSessionActivity.EXTRA_TITLE_ID, row.id)
            .apply { if (epic != null) EpicClientAction.authorize(this, row.directTitle(), epic) })
    }

    fun launch(
        type: GuestSessionType,
        game: String? = null,
        recordLaunch: Boolean = true,
        title: String? = null,
        direct: Boolean = false,
        steamDir: String? = null,
        steamAction: SteamClientAction? = null,
        setupTool: SteamProtonTool? = null,
    ): Boolean = startSession {
        val intent = Intent(activity, LinuxSessionActivity::class.java)
            .putExtra(LinuxSessionActivity.EXTRA_TYPE, type.code)
        if (game != null) intent.putExtra(LinuxSessionActivity.EXTRA_GAME, game)
        if (setupTool != null) {
            val dir = steamDir ?: requireNotNull(GuestRuntimeFiles.defaultSteamDir(activity)).absolutePath
            intent.putExtra(LinuxSessionActivity.EXTRA_STEAM_DIR, dir)
            intent.putExtra(SteamProtonSetup.EXTRA, SteamProtonSetup.authorize(requireNotNull(game), dir, setupTool))
        } else if (!steamDir.isNullOrBlank()) {
            intent.putExtra(LinuxSessionActivity.EXTRA_STEAM_DIR, steamDir)
        }
        if (steamAction != null) {
            intent.putExtra(LinuxSessionActivity.EXTRA_STEAM_ACTION, LocalRuntimeStateProvider.authorizeSteamAction(steamAction))
        }
        if (title != null) intent.putExtra(LinuxSessionActivity.EXTRA_GAME_TITLE, title)
        if (direct && game != null) intent.putExtra(LinuxSessionActivity.EXTRA_DIRECT, true)
        activity.startActivity(intent)
        if (recordLaunch && game != null) {
            ComponentManager.submit({ ComponentManager.recordLaunch(activity, game) }) { result ->
                result.onFailure { android.util.Log.w("SteamLibrary", "Could not record launch", it) }
            }
        }
    }

    private fun launchLinuxImportRootfs() {
        try {
            activity.startActivity(
                Intent(activity, LinuxSessionActivity::class.java)
                    .putExtra(LinuxSessionActivity.EXTRA_TYPE, GuestSessionType.STEAM.code)
                    .putExtra(LinuxSessionActivity.EXTRA_IMPORT_ROOTFS, true),
            )
        } catch (failure: Exception) {
            showLaunchFailure(activity, failure, uiText(R.string.session_image_import))
        }
    }

    fun showRoutes(route: Int, readyTypes: Set<GuestSessionType>, gpu: String?) {
        val gpuLabel = gpu ?: uiText(R.string.session_gpu)
        val sheet = LunetSheet(activity, uiText(R.string.session_linux))
        fun importImage() {
            sheet.action(HomeUiText.importSteamImage, icon = R.drawable.ic_add,
                description = uiText(R.string.session_choose_image)) { launchLinuxImportRootfs() }
        }
        when (route) {
            GpuCapabilityProbe.ROUTE_LOCAL -> {
                sheet.text(uiText(R.string.session_supported, gpuLabel))
                for ((type, label) in listOf(
                    GuestSessionType.STEAM to uiText(R.string.session_launch_steam),
                    GuestSessionType.VKCUBE to uiText(R.string.session_vulkan),
                    GuestSessionType.D3D11 to uiText(R.string.session_d3d11),
                )) {
                    val ready = type in readyTypes
                    sheet.action(label, enabled = ready, description = if (ready) "" else uiText(R.string.session_install_first)) {
                        if (type == GuestSessionType.STEAM) {
                            SteamProton.prepareClient(activity) { launch(type, recordLaunch = false) }
                        } else launch(type, recordLaunch = false)
                    }
                }
                importImage()
                sheet.action(uiText(R.string.session_settings), icon = R.drawable.ic_settings,
                    description = uiText(R.string.session_settings_hint)) {
                    GameSettingsSheet.ask(activity) { game ->
                        GameSettingsSheet(activity, HomeReadiness.profileName(GuestSessionType.STEAM), game) {
                            launch(GuestSessionType.STEAM, game, recordLaunch = false)
                        }.show()
                    }
                }
            }
            GpuCapabilityProbe.ROUTE_NEEDS_COMPONENTS -> {
                sheet.text(uiText(R.string.session_setup_help))
                sheet.action(HomeUiText.components, icon = R.drawable.ic_settings) { ComponentsSheet.show(activity) }
                importImage()
            }
            GpuCapabilityProbe.ROUTE_STREAM -> sheet
                .text(uiText(R.string.session_unsupported_paired, gpuLabel))
                .action(uiText(R.string.session_switch_stream), icon = R.drawable.ic_display) { connect() }
            else -> sheet
                .text(uiText(R.string.session_unsupported, gpuLabel))
                .action(HomeUiText.addDevice, icon = R.drawable.ic_add) { addHost() }
        }
        sheet.show()
    }
}
