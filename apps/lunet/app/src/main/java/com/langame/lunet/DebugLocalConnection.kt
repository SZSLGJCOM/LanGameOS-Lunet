package com.langame.lunet

import android.content.Context
import android.content.Intent
import android.content.pm.ApplicationInfo
import android.net.Uri

/** ADB supplies a single selected LAN host to a debuggable app, outside the media path. */
internal object DebugLocalConnection {
    /** Take the one-shot request on the UI thread; Activity restoration must only load storage. */
    fun takeRequest(context: Context, intent: Intent, recreated: Boolean = false): Boolean {
        val requested = intent.getBooleanExtra("connectLocalHost", false)
        intent.removeExtra("connectLocalHost")
        if (!requested || recreated) return false
        check(context.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0) {
            uiText(R.string.stream_test_unsupported)
        }
        return true
    }

    fun consume(context: Context, store: GrantStore): NearbyGrant {
        val file = context.filesDir.resolve("nearby-grant.json")
        var imported: NearbyGrant? = null
        try {
            check(file.isFile && file.length() in 1..131_072) { uiText(R.string.stream_test_config_invalid) }
            imported = store.importGrant(Uri.fromFile(file))
            // The only plaintext staging file is private to this debuggable app.
            // Persisted host material continues through the existing Keystore owner.
            check(file.delete() || !file.exists()) { uiText(R.string.stream_test_config_cleanup_failed) }
            return imported
        } catch (failure: Exception) {
            imported?.close()
            if (file.exists() && !file.delete()) {
                failure.addSuppressed(IllegalStateException(uiText(R.string.stream_test_config_cleanup_failed)))
            }
            throw failure
        }
    }
}
