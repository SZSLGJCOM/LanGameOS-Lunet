package com.langame.lunet

import android.app.Activity
import android.app.Dialog
import android.content.ActivityNotFoundException
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import java.util.concurrent.atomic.AtomicBoolean

/** System document picker, using the same platform-fragment pattern as the game importer. */
@Suppress("DEPRECATION")
class ComponentSetupImportFragment : android.app.Fragment() {
    private var launched = false
    private var onImported: (() -> Unit)? = null
    private var returning: ReturnPick? = null
    private var handedOff = false
    private var consumed = false

    @Deprecated("Platform fragment lifecycle")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        launched = savedInstanceState?.getBoolean("launched") ?: false
        // A recreated return-mode fragment has lost its intent: never fall back to ordinary show.
        if (arguments?.getBoolean("setupReturn") == true && returning?.pending != true) {
            consumed = true; remove(); return
        }
        if (launched) return
        launched = true
        try {
            startActivityForResult(Intent(Intent.ACTION_OPEN_DOCUMENT)
                .addCategory(Intent.CATEGORY_OPENABLE).setType("*/*")
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION), REQUEST)
        } catch (_: ActivityNotFoundException) {
            returning?.cancel()
            activity?.let { LunetSheet(it, uiText(R.string.setup_picker_failed)).text(uiText(R.string.setup_no_picker)).show() }
            remove()
        }
    }

    @Deprecated("Platform fragment lifecycle")
    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        outState.putBoolean("launched", launched)
    }

    @Deprecated("Platform fragment result")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (requestCode != REQUEST || consumed) return
        consumed = true
        val owner = activity
        val uri = data?.data
        val type = GuestSessionType.entries.firstOrNull { it.code == arguments?.getString("type") } ?: GuestSessionType.STEAM
        val result = returning
        if (owner == null || resultCode != Activity.RESULT_OK || uri == null) {
            remove()
            result?.cancel()
            return
        }
        handedOff = true
        remove()
        previewLoaded(owner, type, onImported ?: { ComponentSetupFlow.show(owner, type) }, result, uri)
    }

    @Deprecated("Platform fragment lifecycle")
    override fun onDestroy() {
        if (!handedOff) returning?.cancel()
        super.onDestroy()
    }

    private fun remove() {
        fragmentManager?.beginTransaction()?.remove(this)?.commitAllowingStateLoss()
    }

    internal companion object {
        private const val TAG = "lunet-setup-import"
        private const val REQUEST = 7202
        private val main = Handler(Looper.getMainLooper())

        fun offerDefault(
            activity: Activity,
            type: GuestSessionType,
            onCancelled: (() -> Unit)? = null,
            onImported: () -> Unit,
        ) {
            val draft = onCancelled?.let { ReturnPick(activity, onImported, it) }
            previewLoaded(activity, type, onImported, draft)
        }

        fun pick(
            activity: Activity,
            type: GuestSessionType = GuestSessionType.STEAM,
            onCancelled: (() -> Unit)? = null,
            onImported: () -> Unit = { ComponentSetupFlow.show(activity, type) },
        ) {
            val draft = onCancelled?.let { ReturnPick(activity, onImported, it) }
            if (!openPicker(activity, type, onImported, draft)) draft?.cancel()
        }

        /** A draft retry keeps its dialog if the picker cannot open. */
        private fun openPicker(
            activity: Activity,
            type: GuestSessionType,
            onImported: () -> Unit,
            draft: ReturnPick?,
        ): Boolean {
            if (draft?.alive() == false) return false
            val manager = activity.fragmentManager
            if (manager.isStateSaved || manager.findFragmentByTag(TAG) != null) return false
            draft?.advance()
            try {
                manager.beginTransaction().add(ComponentSetupImportFragment().apply {
                    arguments = Bundle().apply {
                        putString("type", type.code)
                        putBoolean("setupReturn", draft != null)
                    }
                    this.onImported = onImported
                    returning = draft
                }, TAG).commit()
            } catch (error: RuntimeException) {
                draft?.cancel()
                throw error
            }
            return true
        }

        private class ReturnPick(private val activity: Activity, onImported: () -> Unit, onCancelled: () -> Unit) {
            private var dialog: Dialog? = null
            private val result = SetupCatalogPick({ release(); onImported() }, { release(); onCancelled() })
            private val lifecycle = object : android.app.Application.ActivityLifecycleCallbacks {
                override fun onActivityDestroyed(owner: Activity) { if (owner === activity) cancel() }
                override fun onActivityCreated(owner: Activity, state: Bundle?) = Unit
                override fun onActivityStarted(owner: Activity) = Unit
                override fun onActivityResumed(owner: Activity) = Unit
                override fun onActivityPaused(owner: Activity) = Unit
                override fun onActivityStopped(owner: Activity) = Unit
                override fun onActivitySaveInstanceState(owner: Activity, state: Bundle) = Unit
            }
            init { activity.application.registerActivityLifecycleCallbacks(lifecycle) }
            val pending: Boolean get() = result.pending
            fun alive(): Boolean {
                if (!pending) return false
                if (activity.isFinishing || activity.isDestroyed) { cancel(); return false }
                return true
            }
            fun cancel() { result.cancel() }
            fun imported() { if (alive()) result.imported() }
            fun advance() { val previous = dialog; dialog = null; previous?.dismiss() }
            private fun release() {
                activity.application.unregisterActivityLifecycleCallbacks(lifecycle)
                advance()
            }
            fun show(sheet: LunetSheet): Dialog? {
                if (!alive()) return null
                advance()
                val shown = sheet.dialog
                sheet.alsoOnClosing { if (dialog === shown) { dialog = null; cancel() } }
                dialog = shown
                return sheet.show()
            }
        }

        private fun previewLoaded(
            activity: Activity,
            type: GuestSessionType,
            onImported: () -> Unit,
            returning: ReturnPick?,
            uri: Uri? = null,
        ) {
            val fromDefault = uri == null
            val cancelled = AtomicBoolean()
            val sheet = LunetSheet(activity, uiText(R.string.setup_review_config))
                .text(if (fromDefault) uiText(R.string.setup_checking_default) else uiText(R.string.setup_checking_config))
                .alsoOnClosing { cancelled.set(true) }
            val checking = if (returning != null) returning.show(sheet) ?: return else sheet.show()
            val app = activity.applicationContext
            ComponentManager.submit({
                check(!cancelled.get() && returning?.pending != false) { uiText(R.string.setup_picker_cancelled) }
                if (uri == null) {
                    DefaultSetupSource.loadForReview(app, cancelled::get)
                } else {
                    val bundle = app.contentResolver.openInputStream(uri)?.use(SetupConfigInput::read)
                        ?: error(uiText(R.string.setup_cannot_read))
                    SetupPreview(bundle, ComponentManager.previewSetup(app, bundle))
                }
            }) { result -> main.post {
                if (cancelled.get() || !checking.isShowing) { returning?.cancel(); return@post }
                if (returning != null) {
                    if (!returning.alive()) return@post
                    returning.advance()
                } else checking.dismiss()
                if (activity.isFinishing || activity.isDestroyed) { returning?.cancel(); return@post }
                result.fold(
                    onSuccess = { review(activity, it, type, onImported, returning, fromDefault) },
                    onFailure = { showFailed(activity, it, type, onImported, fromDefault, returning) },
                )
            } }
        }

        private fun review(
            activity: Activity,
            preview: SetupPreview,
            type: GuestSessionType,
            onImported: () -> Unit,
            returning: ReturnPick?,
            fromDefault: Boolean,
        ) {
            val summary = preview.summary
            val signed = summary.getString("signature") == "verified"
            val sheet = if (preview.managed) {
                val offline = summary.optBoolean("offline") || UpdateSources.folder(activity) != null
                val note = if (offline) R.string.setup_offline_selection else R.string.setup_online_selection
                LunetSheet(activity, ComponentSetupText.title).text(uiText(note))
            } else {
                // A stand-alone catalog signature does not cover the supplied hosts or proxy.
                val hosts = summary.getJSONArray("hosts")
                val sourceText = (0 until hosts.length()).joinToString("\n") { hosts.getString(it) } +
                    summary.optString("proxyHost").takeIf { it.isNotBlank() }?.let { uiText(R.string.setup_proxy, it) }.orEmpty()
                val offline = summary.optBoolean("offline")
                val count = summary.getInt("componentCount")
                val note = uiText(if (offline) R.string.setup_offline_selection else R.string.setup_online_selection)
                LunetSheet(activity, uiText(R.string.setup_confirm_source))
                    .text(uiQuantity(R.plurals.setup_file_summary, count, count, ComponentSetupText.size(summary.getLong("downloadBytes")), note))
                    .section(uiText(if (offline) R.string.setup_offline_source else R.string.update_catalog_sources))
                    .text(if (offline) uiText(R.string.setup_bundled) else sourceText)
                    .text(if (offline) uiText(R.string.setup_offline_verified)
                        else if (signed) uiText(R.string.setup_online_verified)
                        else uiText(R.string.setup_unverified))
            }
            sheet.action(uiText(if (signed) R.string.setup_accept else R.string.setup_trust),
                description = uiText(R.string.setup_accept_desc), dismissBeforeAction = returning == null) {
                if (returning != null && !returning.alive()) return@action
                val saving = LunetSheet(activity, uiText(R.string.setup_save_config)).text(uiText(R.string.setup_saving))
                val working = if (returning != null) returning.show(saving) ?: return@action else saving.show()
                ComponentManager.submit({
                    check(returning?.pending != false) { uiText(R.string.setup_picker_cancelled) }
                    ComponentManager.importSetup(activity.applicationContext, preview.bundle, requireVerified = fromDefault)
                }) { result -> main.post {
                    if (returning != null) {
                        if (!returning.alive()) return@post
                        if (!working.isShowing) { returning.cancel(); return@post }
                        returning.advance()
                    } else working.dismiss()
                    if (activity.isFinishing || activity.isDestroyed) { returning?.cancel(); return@post }
                    result.fold(
                        onSuccess = { if (returning != null) returning.imported() else onImported() },
                        onFailure = { showFailed(activity, it, type, onImported, fromDefault, returning) },
                    )
                } }
            }
            if (fromDefault) {
                sheet.action(ComponentSetupText.pickSetup, description = ComponentSetupText.pickSetupDesc,
                    dismissBeforeAction = returning == null) {
                    openPicker(activity, type, onImported, returning)
                }
            }
            if (returning != null) returning.show(sheet) else sheet.show()
        }

        private fun showFailed(
            activity: Activity,
            error: Throwable,
            type: GuestSessionType,
            onImported: () -> Unit,
            fromDefault: Boolean,
            returning: ReturnPick?,
        ) {
            val sheet = LunetSheet(activity, uiText(R.string.setup_import_failed)).failure(ComponentSetupText.reason(error), error)
            fun retryDefault() = previewLoaded(activity, type, onImported, returning)
            sheet.setupSources(
                dismissBeforeAction = returning == null,
                fetchDefault = if (fromDefault) ::retryDefault else null,
            ) { openPicker(activity, type, onImported, returning) }
            if (returning != null) returning.show(sheet) else sheet.show()
        }
    }
}
