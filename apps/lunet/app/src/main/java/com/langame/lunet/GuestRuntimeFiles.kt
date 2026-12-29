package com.langame.lunet

import android.content.Context
import java.io.File

/** Guest files shared by component-backed sessions and standalone image checks. */
internal object GuestRuntimeFiles {
    val vkcubeProgram = listOf("/usr/bin/vkcube", "--wsi", "wayland")
    val d3d11Program = listOf("/usr/bin/lunet-d3d11")

    /** Image shared by the Vulkan and D3D11 checks. */
    const val BUNDLE_SHA256 = "50de073ed337ff474616bf1b0cbeea4a4a88807d2ea6d0736aa4e1a455229df1"
    /** Steam system image with the guest PanVK driver. */
    const val STEAMOS_BUNDLE_SHA256: String = "b0b0760d0707b80cda2f4e8c08216c99426a149cc11adb0c6ac779aa3b345ac4"

    fun bundle(context: Context, type: GuestSessionType) =
        File(context.filesDir, type.bundleName)

    fun bundleSha256(type: GuestSessionType): String = when (type) {
        GuestSessionType.VKCUBE, GuestSessionType.D3D11 -> BUNDLE_SHA256
        GuestSessionType.STEAM, GuestSessionType.X11ECHO, GuestSessionType.XIMECHO -> STEAMOS_BUNDLE_SHA256
        // No pinned bundle: the desktop rootfs only comes from the component store.
        GuestSessionType.DESKTOP -> ""
    }

    /** Only tests presence. Import verifies the entire image against the pinned SHA-256. */
    fun hasBundle(context: Context, type: GuestSessionType): Boolean =
        bundle(context, type).isFile

    private var bundled: GuestAssets? = null

    @Synchronized
    private fun assets(context: Context): GuestAssets {
        val directory = File(context.filesDir, "guest")
        bundled?.takeIf { it.directory == directory }?.let { return it }
        return GuestAssets(directory, context.assets::open).also { bundled = it }
    }

    fun stageProtonTool(context: Context, tool: SteamProtonTool): Boolean =
        assets(context).install("${tool.id}.tar.zst")

    fun ensureGuestDxvkSarekBundle(context: Context): Boolean =
        assets(context).install("dxvk-sarek-arm64ec.tar.zst")

    fun stageSessionFiles(context: Context) {
        XkbData.install(context)
        val store = assets(context)
        store.install("liblunet-evdev-x86_64.so")
        store.install("lunet-steamclient64.dll")
        store.install("lunet-steam-agent.exe")
        store.install("wine-media-arm64ec.tar.zst")
        val mobile64 = store.install("dxvk-d3d9-arm64x.dll")
        val mobile32 = store.install("dxvk-d3d9-x32.dll")
        check(mobile64 == mobile32) { uiText(R.string.session_verify_failed) }
        ensureGuestDxvkSarekBundle(context)
    }

    fun defaultSteamDir(context: Context): File? {
        val internal = File(context.filesDir, "steam")
        if (File(internal, "steamrtarm64/steam").isFile) return internal
        // Existing external libraries keep their identity; new installs need executable
        // app-private storage (Android shared storage does not allow native executables).
        val external = context.getExternalFilesDir(null)?.let { File(it, "steam") }
        if (external?.list()?.isNotEmpty() == true) return external
        return internal
    }
}

/** Guest session kinds; [code] must match `KIND_*` in `android_guest_session/config.rs`. */
internal enum class GuestSessionType(val code: String, val bundleName: String, val rootfsDir: String) {
    VKCUBE("vkcube", "lunet-rootfs-m1-aarch64.tar.zst", "guest/rootfs"),
    STEAM("steam", "lunet-rootfs-steamos-aarch64.tar.zst", "guest/rootfs-steamos"),
    /** Wine + DXVK D3D11 smoke on the vkcube rootfs slot; longer first-frame budget (Wine prefix boot). */
    D3D11("d3d11", "lunet-rootfs-m1-aarch64.tar.zst", "guest/rootfs"),
    /** X11 input test using the Steam image. */
    X11ECHO("x11echo", "lunet-rootfs-steamos-aarch64.tar.zst", "guest/rootfs-steamos"),
    /** XIM input test using the Steam image. */
    XIMECHO("ximecho", "lunet-rootfs-steamos-aarch64.tar.zst", "guest/rootfs-steamos"),
    /** KDE Plasma desktop: component store `rootfsDesktop` only (never a bundle; bundle fields unused). */
    DESKTOP("desktop", "lunet-rootfs-desktop-aarch64.tar.zst", "guest/rootfs-desktop");

    /** A direct Wine launch needs the installed component set even if a Steam image is present. */
    fun acceptsSteamImage(direct: Boolean): Boolean = !direct && (this == STEAM || this == X11ECHO || this == XIMECHO)

    companion object {
        // The two AHB probes use the XIM guest but select distinct native renderers.
        fun fromKind(kind: String?): GuestSessionType = when (kind) {
            "ahb-direct-test", "ahb-gpu-host-test" -> XIMECHO
            else -> entries.firstOrNull { it.code == kind } ?: VKCUBE
        }
    }
}
