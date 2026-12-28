package com.langame.lunet

import android.app.Activity
import android.content.ContentResolver
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.provider.DocumentsContract
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.locks.ReentrantLock

/** Copy a confirmed selection and rescan only when at least one game is available. */
internal class HomeImportJob(private val context: Context) {
    private val importer = LocalGameImporter(context)

    fun run(
        source: TitleSource,
        treeUri: Uri,
        selected: List<ImportNode>?,
        progress: (Int, Int, Long, Long) -> Unit,
        cancel: () -> Boolean,
    ): ImportReport {
        if (cancel()) return ImportReport(source, emptyList(), cancelled = true)
        val games = selected ?: try {
            listOf(importer.node(treeUri))
        } catch (e: Exception) {
            return ImportReport(source, listOf(
                LocalGameImportResult.Failed(source, null, ImportFailureReason.SourceUnreadable, e.message ?: e.javaClass.simpleName)
            ))
        }
        return when (source) {
            TitleSource.Local, TitleSource.Gog -> {
                val internal = HomeImport.internalDir(source, context.filesDir)
                val target = importer.base?.resolve(source.libraryName)
                val batch = LocalBatchImport.run(
                    games, target, source, StorageVolumes.otherLibraries(context, source.libraryName, target),
                    shadowed = { HomeImport.localShadowed(it, internal) }, progress = progress, cancel = cancel,
                )
                ImportReport(source, batch.results, shadowed = batch.shadowed,
                    scan = rescan(source, batch.results), cancelled = batch.cancelled)
            }
            TitleSource.Epic -> epic(treeUri, games.single(), { copied, total -> progress(0, 1, copied, total) }, cancel)
        }
    }

    private fun epic(treeUri: Uri, root: ImportNode, progress: ImportProgress, cancel: () -> Boolean): ImportReport {
        val internal = HomeImport.internalDir(TitleSource.Epic, context.filesDir)
        val found = HomeImportSaf.epicAppNames(context.contentResolver, treeUri)
            ?: return ImportReport(TitleSource.Epic, listOf(
                LocalGameImportResult.Failed(TitleSource.Epic, null, ImportFailureReason.SourceUnreadable, "")
            ))
        val internalIds = HomeImport.epicInternalIds(internal) { LocalGameImporter.parseEpicManifest(it).appName }
        val (unshadowed, shadowed) = HomeImport.splitEpic(found, internalIds)
        // Already on another storage volume: reported as imported, not copied again.
        val target = importer.base?.resolve(TitleSource.Epic.libraryName)
        val others = StorageVolumes.otherLibraries(context, TitleSource.Epic.libraryName, target)
        val elsewhere = StorageVolumes.epicCopies(others) { dir ->
            StorageVolumes.epicManifests(dir, LocalGameImporter::parseEpicManifest)
        }
        val already = unshadowed.filter { it in elsewhere }.map { name ->
            val copy = elsewhere.getValue(name)
            LocalGameImportResult.AlreadyImported(DirectTitle(TitleSource.Epic, copy.epicDir, name), copy.installDir)
        }
        val allowed = unshadowed.filter { it !in elsewhere }
        if (found.isNotEmpty() && allowed.isEmpty()) {
            return ImportReport(TitleSource.Epic, already, shadowed = shadowed,
                scan = if (already.isEmpty()) null else rescan(TitleSource.Epic, already))
        }
        // Still report malformed items, but never copy an ID that did not pass the volume checks.
        val names = allowed.toSet()
        if (cancel()) return ImportReport(TitleSource.Epic, already, shadowed = shadowed)
        val results = already + LocalGameImports.importEpic(
            root, target, LocalGameImporter::parseEpicManifest, appNames = names, progress = progress, cancel = cancel,
        )
        return ImportReport(TitleSource.Epic, results, shadowed = shadowed, scan = rescan(TitleSource.Epic, results))
    }

    private fun rescan(source: TitleSource, results: List<LocalGameImportResult>): TitleScan? =
        if (results.none { it !is LocalGameImportResult.Failed }) null
        else runCatching { HomeTitles.scan(context, source) }
            .getOrElse { TitleScan(emptyList(), emptyList(), it.message ?: it.javaClass.simpleName) }
}

/** Read Epic AppNames before copying so internal and removable libraries take precedence. */
internal object HomeImportSaf {
    private const val COL_ID = DocumentsContract.Document.COLUMN_DOCUMENT_ID
    private const val COL_NAME = DocumentsContract.Document.COLUMN_DISPLAY_NAME
    private const val COL_MIME = DocumentsContract.Document.COLUMN_MIME_TYPE
    private const val DIR = DocumentsContract.Document.MIME_TYPE_DIR

    /** Title AppNames of the `.item` files in `Manifests` of the picked folder; empty without manifests, null when unreadable. */
    fun epicAppNames(resolver: ContentResolver, tree: Uri): List<String>? = runCatching {
        val root = DocumentsContract.getTreeDocumentId(tree)
        epicAppNames(
            rootDocumentId = root,
            listChildren = { parent -> queryChildren(resolver, tree, parent) },
            appNameFromItem = { id ->
                val text = read(resolver, DocumentsContract.buildDocumentUriUsingTree(tree, id))
                if (text == null) null
                else LocalGameImporter.parseEpicManifest(text.trimStart('\uFEFF')).takeIf { it.isTitle }?.appName
            },
        )
    }.getOrNull()

    /**
     * Shared core used by [epicAppNames] after the tree document id is known.
     * [listChildren] returns null when `query` returned null; that is unreadable and
     * must be returned as null, not emptyList. An empty listing or a tree without
     * any .item files stays emptyList. Throws from [listChildren] are not swallowed here.
     * Each [appNameFromItem] failure is skipped and does not fail the whole list.
     */
    internal fun epicAppNames(
        rootDocumentId: String,
        listChildren: (parentDocumentId: String) -> List<Triple<String, String, Boolean>>?,
        appNameFromItem: (documentId: String) -> String?,
    ): List<String>? {
        val rootKids = listChildren(rootDocumentId) ?: return null
        val manifests = LocalGameImports.epicManifestFolder(rootKids) { if (it.third) it.second else null }
        val itemKids = if (manifests == null) rootKids else listChildren(manifests.first) ?: return null
        return itemKids
            .filter { !it.third && it.second.endsWith(".item", ignoreCase = true) }
            .mapNotNull { (id, _, _) -> runCatching { appNameFromItem(id) }.getOrNull() }
            .filter(DirectTitleIds::isValid)
    }

    /** null `query` → null (domain decides empty vs unreadable); query throws propagate. */
    private fun queryChildren(
        resolver: ContentResolver,
        tree: Uri,
        parent: String,
    ): List<Triple<String, String, Boolean>>? {
        val uri = DocumentsContract.buildChildDocumentsUriUsingTree(tree, parent)
        val cursor = resolver.query(uri, arrayOf(COL_ID, COL_NAME, COL_MIME), null, null, null) ?: return null
        return cursor.use {
            val out = mutableListOf<Triple<String, String, Boolean>>()
            while (it.moveToNext()) {
                val id = it.getString(0) ?: continue
                out += Triple(id, it.getString(1) ?: "", it.getString(2) == DIR)
            }
            out
        }
    }

    private fun read(resolver: ContentResolver, uri: Uri): String? = resolver.openInputStream(uri)?.use { input ->
        val out = ByteArrayOutputStream()
        val buffer = ByteArray(16 * 1024)
        while (true) {
            val n = input.read(buffer)
            if (n < 0) break
            out.write(buffer, 0, n)
            if (out.size() > LocalGameImports.MAX_MANIFEST) return null
        }
        out.toString(Charsets.UTF_8.name())
    }
}

/**
 * Asks the system folder picker for one folder to import, without touching the activity's own
 * result handling: a headless platform fragment (stable [TAG]) starts the picker and receives the
 * result. The import source lives in the fragment's arguments and a "picker already open" flag in
 * its saved state, so when the activity is recreated while the picker is open the restored
 * fragment gets the result instead of opening a second picker. The picked folder goes to
 * [HomeImportPicks], which hands it to the home view attached now (or the next one to attach).
 * The grant is only used for this copy; no persistable permission is taken and [LocalGameStore]
 * is not changed.
 */
@Suppress("DEPRECATION")
class HomeImportPickerFragment : android.app.Fragment() {
    private var launched = false

    @Deprecated("Platform fragment lifecycle")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        launched = savedInstanceState?.getBoolean(STATE_LAUNCHED, false) ?: false
        if (!HomeImportPickerState.shouldLaunch(launched)) return
        launched = true
        val picker = Intent(Intent.ACTION_OPEN_DOCUMENT_TREE).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        try {
            startActivityForResult(picker, REQUEST)
        } catch (e: Exception) {
            activity?.let { host ->
                LunetSheet(host, HomeUiText.importFailedTitle, compact = true).failure(HomeUiText.pickerUnavailable, e).show()
            }
            finish(null)
        }
    }

    @Deprecated("Platform fragment lifecycle")
    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        // Always non-empty, so the restored fragment sees it and does not open the picker again.
        outState.putBoolean(STATE_LAUNCHED, launched)
    }

    @Deprecated("Platform fragment result")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (requestCode != REQUEST) return
        finish(if (resultCode == Activity.RESULT_OK) data?.data else null)
    }

    private fun finish(uri: Uri?) {
        val source = HomeImportPickerState.source(arguments?.getString(ARG_SOURCE))
        runCatching { fragmentManager?.beginTransaction()?.remove(this)?.commitAllowingStateLoss() }
        HomeImportPickerState.picked(source, uri)?.let(HomeImportPicks::deliver)
    }

    internal companion object {
        private const val REQUEST = 7201
        private const val TAG = "lunet-import-picker"
        private const val ARG_SOURCE = "source"
        private const val STATE_LAUNCHED = "launched"

        /** Opens the picker for [source]; false when it could not be opened. An open picker is reused. */
        fun pick(activity: Activity, source: TitleSource): Boolean = try {
            val manager = activity.fragmentManager
            if (manager.findFragmentByTag(TAG) == null) {
                val fragment = HomeImportPickerFragment().apply {
                    arguments = Bundle().apply { putString(ARG_SOURCE, HomeImportPickerState.encode(source)) }
                }
                manager.beginTransaction().add(fragment, TAG).commitAllowingStateLoss()
            }
            true
        } catch (e: Exception) {
            false
        }
    }
}

/** Process-wide hand-off of picked folders to the attached home view. */
internal val HomeImportPicks = ImportPickRelay<Uri>()

/** Process-wide state of the running import, so a recreated home view picks up progress and the report. */
internal val HomeImportJobs = ImportJobRelay()

/**
 * Startup clean-up of `.lunet-import-*` staging folders left by an import whose process died.
 * The undo itself is the importer's own [LocalGameImports.recover] (journal roll-back, then the
 * folder is deleted); this only counts the folders before and after. An import thread holds
 * [lock] for its whole run, so the sweep never sees a live staging folder: it skips when the
 * lock is taken, and an import started meanwhile waits for the (short) sweep.
 */
internal object HomeImportSweep {
    val lock = ReentrantLock()
    private val swept = AtomicBoolean(false)

    fun start(app: Context, main: Handler, onCleaned: (String) -> Unit) {
        if (!claim(HomeImportJobs.running)) return
        Thread({
            val cleaned = runCatching {
                sweep(LocalGameImporter(app).base)
            }.getOrNull()
            val note = HomeImport.leftoverNote(cleaned) ?: return@Thread
            main.post { onCleaned(note) }
        }, "lunet-import-sweep").start()
    }

    /** Claims the once-per-process sweep; false when it already ran or an import is running. */
    fun claim(running: TitleSource?): Boolean =
        HomeImport.shouldSweep(running, swept.get()) && swept.compareAndSet(false, true)

    /** Recover every library on the install volume, skipping an active import. */
    fun sweep(base: File?): Int? {
        if (!lock.tryLock()) return null
        try {
            if (base == null) return 0
            var cleaned = 0
            for (source in TitleSource.entries) {
                val root = base.resolve(source.libraryName)
                if (!LocalGameImports.isRealDir(root)) continue
                val before = leftovers(root)
                if (before == 0) continue
                LocalGameImports.recover(root)
                cleaned += (before - leftovers(root)).coerceAtLeast(0)
            }
            return cleaned
        } finally {
            lock.unlock()
        }
    }

    fun leftovers(root: File): Int =
        root.listFiles { f -> f.name.startsWith(LocalGameImports.STAGING_PREFIX) && LocalGameImports.isRealDir(f) }?.size ?: 0
}
