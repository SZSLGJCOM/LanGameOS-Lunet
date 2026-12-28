package com.langame.lunet

import android.content.Context
import java.io.File

/**
 * Debug-build-only development settings for component testing on an emulator. The release
 * source set has a twin that disables every one of these, so none can reach a release APK.
 *
 * - [trustedKeyHex]: ed25519 public key of the local development catalog signer. Its private
 *   key never lives in the repository.
 * - [allowDevHttp]: accept `http://10.0.2.2` / loopback component sources (emulator host).
 * - [devTier]: GPU tier override read from `files/components/dev_tier` (absent = detected).
 */
internal object DevComponentConfig {
    const val trustedKeyHex: String = "9478450dfb5cde564b8c205d1cdd37ff697aa00c434b6d5e76dc4f22444073ac"
    const val allowDevHttp: Boolean = true
    /** `am start` extras on MainActivity may install components and start a session (no taps). */
    const val adbAutomation: Boolean = true
    /** Open a home tab or settings via am start extras. Never starts a session. */
    const val previewUiIntents: Boolean = true

    fun devTier(context: Context): String? =
        File(File(context.filesDir, "components"), "dev_tier").takeIf { it.isFile }?.readText()?.trim()?.takeIf { it.isNotEmpty() }
}
