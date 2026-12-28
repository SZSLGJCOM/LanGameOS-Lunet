package com.langame.lunet

import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.database.Cursor
import android.database.MatrixCursor
import android.net.Uri
import android.os.Binder
import android.os.Process

/**
 * Same-package, versioned narrow channel for local runtime session state.
 * Lives in the application process. Callers must share this app's UID.
 * This is Lunet's own provider, not a copy of any third-party class.
 */
internal class LocalRuntimeStateProvider : ContentProvider() {
    override fun onCreate(): Boolean {
        val ctx = context ?: return false
        LocalRuntimeState.bind(ctx)
        return true
    }

    override fun call(method: String, arg: String?, extras: android.os.Bundle?): android.os.Bundle? {
        enforceCaller()
        if (method == SteamProtonDownloads.EXTRA) return SteamProtonDownloads.consume(arg, extras)
        if (method == PcGameLan.METHOD) return PcGameLan.preference(context ?: return null, arg, extras)
        if (method == EpicClientAction.METHOD) return EpicClientAction.consume(arg, extras?.getString("title"))
        if (method == CONSUME_STEAM) {
            val action = synchronized(Companion) {
                val ticket = pendingSteam ?: return null
                if (arg != ticket.first) return null
                pendingSteam = null
                ticket.second
            }
            return android.os.Bundle().apply { putString(CONSUME_STEAM, action.extra) }
        }
        if (method == SessionHudStore.METHOD) {
            return SessionHudStore.preferences(context ?: return null, extras)
        }
        if (method == CHECKPOINT_AFTER_EXIT) {
            val ctx = context ?: return null
            val key = arg ?: return null
            val ticket = extras?.getString(CHECKPOINT_AFTER_EXIT) ?: return null
            val token = Binder.clearCallingIdentity()
            try {
                GameCheckpointSheet.afterExit(ctx, key, ticket)
            } finally {
                Binder.restoreCallingIdentity(token)
            }
            return android.os.Bundle.EMPTY
        }
        if (method == SYNC_AFTER_EXIT) {
            val ctx = context ?: return null
            val key = arg ?: return null
            val token = Binder.clearCallingIdentity()
            try {
                SaveSyncJob.enqueue(ctx, key)
            } finally {
                Binder.restoreCallingIdentity(token)
            }
            return android.os.Bundle.EMPTY
        }
        return super.call(method, arg, extras)
    }

    override fun query(
        uri: Uri,
        projection: Array<out String>?,
        selection: String?,
        selectionArgs: Array<out String>?,
        sortOrder: String?,
    ): Cursor {
        enforceCaller()
        match(uri)
        val ctx = context ?: return MatrixCursor(LocalRuntimeState.COLUMNS)
        val snapshot = LocalRuntimeState.read(LocalRuntimeState.file(ctx), LocalRuntimeState::pidAlive)
        val cursor = MatrixCursor(LocalRuntimeState.COLUMNS)
        if (snapshot != null) {
            cursor.addRow(
                arrayOf<Any>(
                    snapshot.processName,
                    snapshot.pid,
                    snapshot.handle,
                    if (snapshot.firstPresent) 1 else 0,
                    if (snapshot.failed) 1 else 0,
                ),
            )
        }
        return cursor
    }

    override fun getType(uri: Uri): String {
        enforceCaller()
        match(uri)
        return "vnd.android.cursor.item/vnd.${AUTHORITY_SUFFIX}.state"
    }

    override fun insert(uri: Uri, values: ContentValues?): Uri {
        enforceCaller()
        match(uri)
        val ctx = context ?: error("no context")
        val snapshot = LocalRuntimeState.fromValues(values ?: ContentValues())
        LocalRuntimeState.write(LocalRuntimeState.file(ctx), snapshot)
        return uri(ctx)
    }

    override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?): Int {
        enforceCaller()
        match(uri)
        val ctx = context ?: return 0
        val target = LocalRuntimeState.file(ctx)
        val existed = target.exists()
        if (existed) target.delete()
        return if (existed) 1 else 0
    }

    override fun update(
        uri: Uri,
        values: ContentValues?,
        selection: String?,
        selectionArgs: Array<out String>?,
    ): Int {
        enforceCaller()
        match(uri)
        val ctx = context ?: return 0
        LocalRuntimeState.write(LocalRuntimeState.file(ctx), LocalRuntimeState.fromValues(values ?: ContentValues()))
        return 1
    }

    private fun enforceCaller() {
        if (!LocalRuntimeState.sameAppUid(Binder.getCallingUid(), Process.myUid())) {
            throw SecurityException("local runtime state is only available to this application")
        }
    }

    private fun match(uri: Uri) {
        val expected = context?.let { authority(it) }
        if (expected != null && uri.authority != expected) {
            throw IllegalArgumentException("unsupported runtime state uri: $uri")
        }
        if (uri.path?.trim('/') != PATH_V1) {
            throw IllegalArgumentException("unsupported runtime state uri: $uri")
        }
    }

    companion object {
        // The runtime entry activity is exported. The command itself stays in the home process
        // until the same-UID runtime redeems this one-time reference.
        private const val CONSUME_STEAM = "consumeSteamAction"
        private var pendingSteam: Pair<String, SteamClientAction>? = null

        @Synchronized
        fun authorizeSteamAction(action: SteamClientAction): String {
            val id = java.util.UUID.randomUUID().toString()
            pendingSteam = id to action
            return id
        }

        fun consumeSteamAction(context: Context, id: String): SteamClientAction? {
            val result = context.contentResolver.call(uri(context), CONSUME_STEAM, id, null)
            return SteamClientAction.parse(result?.getString(CONSUME_STEAM))
        }

        private const val CHECKPOINT_AFTER_EXIT = "checkpointAfterExit"

        fun checkpointAfterExit(context: Context, key: String, ticket: String): Boolean {
            val extras = android.os.Bundle().apply { putString(CHECKPOINT_AFTER_EXIT, ticket) }
            return try {
                context.contentResolver.call(uri(context), CHECKPOINT_AFTER_EXIT, key, extras) != null
            } catch (_: RuntimeException) {
                false
            }
        }

        private const val SYNC_AFTER_EXIT = "syncAfterExit"

        fun syncAfterExit(context: Context, key: String) {
            try {
                context.contentResolver.call(uri(context), SYNC_AFTER_EXIT, key, null)
            } catch (_: RuntimeException) {
                android.util.Log.w("SaveSync", "Home process unavailable. Will check on next launch")
            }
        }

        const val AUTHORITY_SUFFIX = "runtime-state"
        const val PATH_V1 = "state/v1"

        fun authority(context: Context): String = "${context.packageName}.$AUTHORITY_SUFFIX"

        fun uri(context: Context): Uri =
            Uri.parse("content://${authority(context)}/$PATH_V1")
    }
}
