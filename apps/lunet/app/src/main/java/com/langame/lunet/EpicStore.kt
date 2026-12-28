package com.langame.lunet

import android.content.Context
import java.io.File

/** A local description of an Epic product. Only the launcher can establish entitlement. */
internal data class EpicProduct(val namespace: String, val catalogId: String, val appName: String) {
    init {
        require(listOf(namespace, catalogId, appName).all { validId(it) }) { uiText(R.string.epic_invalid_id) }
    }

    private val uri get() = "com.epicgames.launcher://apps/$namespace%3A$catalogId%3A$appName"
    fun launchUri() = "$uri?action=launch"
    fun installUri() = "$uri?action=install"

    companion object {
        private val idPattern = Regex("[a-zA-Z0-9][a-zA-Z0-9_.-]{0,254}")
        fun validId(value: String?) = value != null && idPattern.matches(value)

        fun fromActivation(activation: String?, appName: String): EpicProduct? {
            val parts = activation?.removePrefix("com.epicgames.launcher://apps/")
                ?.removeSuffix("?action=launch")?.split("%3A", limit = 4) ?: return null
            if (parts.size != 3 || parts[2] != appName) return null
            return from(parts[0], parts[1], appName)?.takeIf { it.launchUri() == activation }
        }

        fun from(namespace: String?, catalogId: String?, appName: String): EpicProduct? {
            if (!validId(namespace) || !validId(catalogId) || !validId(appName)) return null
            return EpicProduct(requireNotNull(namespace), requireNotNull(catalogId), appName)
        }
    }
}

private val EpicInstall.product get() = EpicProduct.from(namespace, catalogId, appName)

/** An imported folder and the client's installation are independent copies. */
internal data class EpicListing(
    val install: EpicInstall?,
    val metadata: EpicCatalogEntry?,
    val imported: Boolean,
) {
    val product = if (install != null) install.product else metadata?.product
    val installStatus: String get() = when {
        install?.complete == true -> uiText(R.string.epic_installed)
        install?.previousVersion != null -> uiText(R.string.epic_update_incomplete)
        install != null -> uiText(R.string.epic_install_incomplete)
        else -> uiText(R.string.epic_not_installed)
    }
    val label: String get() = when {
        install?.complete == true -> uiText(R.string.epic_install_status, installStatus)
        install != null -> installStatus
        metadata?.clientLibrary == true -> uiText(R.string.epic_purchased_status, installStatus)
        else -> uiText(R.string.epic_snapshot_status, installStatus)
    }
}

/** Artwork on an imported copy belongs to its own manifest, even when the client also has this AppName. */
internal val TitleRow.epicProduct: EpicProduct?
    get() = when {
        source != TitleSource.Epic -> null
        epic == null || epic.imported -> manifestProduct
        else -> epic.product
    }?.takeIf { it.appName == id }

internal val TitleRow.epicCoverUrl: String?
    get() {
        val product = epicProduct ?: return null
        return epic?.metadata?.takeIf { it.product == product }?.coverUrl
    }

internal enum class EpicGameAction(private val labelRes: Int) {
    Launch(R.string.epic_launch),
    Install(R.string.epic_install),
    Library(R.string.epic_open_library),
    Launcher(R.string.epic_open_launcher);

    val label: String get() = uiText(labelRes)

    val opensManagement get() = this == Library || this == Launcher
}

internal val TitleRow.epicAction: EpicGameAction?
    get() = when {
        source != TitleSource.Epic -> null
        epic == null || epic.imported -> if (error == "launcher_required") EpicGameAction.Launcher else null
        epic.product == null -> EpicGameAction.Library
        epic.install == null -> EpicGameAction.Install
        epic.install.complete -> EpicGameAction.Launch
        else -> EpicGameAction.Library
    }

internal data class EpicStoreState(
    val installed: Boolean,
    val snapshots: Int,
    val pending: Int,
    val invalid: Int,
    val accounts: List<EpicLibraryAccount>,
    val selected: String?,
    val owned: Int,
) {
    val account get() = accounts.firstOrNull { it.key == selected }
    val summary get() = when {
        selected == EpicStore.HIDDEN -> uiText(R.string.epic_installed_only)
        selected == EpicStore.SNAPSHOT -> uiQuantity(R.plurals.epic_snapshot_count, snapshots, snapshots)
        account != null -> uiText(R.string.epic_purchased_count, account?.label, owned)
        accounts.isNotEmpty() -> uiText(R.string.epic_choose_account)
        else -> null
    }
}

internal object EpicStore {
    // Invalid as an Epic product id. The account/session entry never creates a library card.
    const val CLIENT = ":launcher"
    const val HIDDEN = ":local"
    const val SNAPSHOT = ":snapshot"
    private fun prefs(context: Context) = context.getSharedPreferences("epic-library", Context.MODE_PRIVATE)
    fun select(context: Context, selected: String?) {
        prefs(context).edit().putString("source", selected).apply()
    }

    // Android can expose filesDir as /data/user/0/... while realpath returns /data/data/...
    // Resolve just that trusted alias. A redirected component, prefix or user directory must
    // still fail the no-follow checks when reading client files.
    fun prefix(context: Context) = File(context.filesDir.canonicalFile, "components/prefixes/vkcube")
    fun client(context: Context) = DirectTitle(TitleSource.Epic, prefix(context), CLIENT)
    fun managed(context: Context, title: DirectTitle) =
        title.source == TitleSource.Epic && title.libraryDir == prefix(context)

    fun scan(context: Context, local: TitleScan): TitleScan {
        val shared = prefix(context)
        val problems = mutableListOf<String>()
        local.failure?.let { problems.add(it) }
        fun <T> read(label: String, fallback: T, load: () -> T): T = try {
            load()
        } catch (_: java.io.IOException) {
            problems.add(uiText(R.string.epic_read_failed, label))
            fallback
        } catch (_: IllegalArgumentException) {
            problems.add(uiText(R.string.epic_unsupported_format, label))
            fallback
        }
        val records = read(uiText(R.string.epic_install_records), EpicInstallScan(emptyList())) { EpicInstallIndex.scan(shared) }
        val catalog = read(uiText(R.string.epic_cover_directory), emptyList()) { EpicCatalog.scan(shared) }
        val accounts = read(uiText(R.string.epic_account_directory), emptyList()) { EpicCatalog.accounts(shared) }
        val saved = prefs(context).getString("source", null)
        val source = saved ?: accounts.singleOrNull()?.key
        val snapshots = read(uiText(R.string.epic_snapshot), emptyList()) { EpicCatalog.load(context.noBackupFilesDir) }
        val entries = when {
            source == SNAPSHOT -> snapshots
            source == null || accounts.none { it.key == source } -> emptyList()
            else -> read(uiText(R.string.epic_purchases), emptyList()) { EpicCatalog.library(shared, catalog, source) }
        }
        val launcher = read(uiText(R.string.epic_launcher), false) { EpicClientFiles.launcher(shared) != null }
        val scanned = local.copy(failure = problems.takeIf { it.isNotEmpty() }?.joinToString("\n"))
        return merge(scanned, shared, records, catalog, entries, launcher, accounts, source, snapshots.size)
    }

    fun merge(
        local: TitleScan, shared: File, records: EpicInstallScan, catalog: List<EpicCatalogEntry>,
        library: List<EpicCatalogEntry>, launcher: Boolean, accounts: List<EpicLibraryAccount> = emptyList(),
        selected: String? = null, snapshotSize: Int = 0,
    ): TitleScan {
        val installs = records.games.associateBy { it.appName }
        val owned = library.filter { it.owned }.associateBy { it.appName }
        val metadata = catalog.associateBy { it.product }
        fun item(id: String, imported: TitleRow? = null): EpicListing {
            val install = installs[id]
            val account = owned[id]
            val product = when {
                imported != null -> imported.epicProduct
                install != null -> install.product
                else -> account?.product
            }
            val entry = product?.let { key ->
                val info = metadata[key]
                account?.takeIf { it.product == key }?.withArtworkFrom(info) ?: info
            }
            return EpicListing(install?.takeIf { product == null || it.product == product }, entry, imported != null)
        }
        val rows = local.rows.map { row -> row.copy(epic = item(row.id, row)) }.toMutableList()
        val seen = rows.mapTo(hashSetOf()) { it.id }
        // A catalog can contain recommendations and games from other accounts. Keep it out of
        // the player's collection. Only the selected library supplies uninstalled cards.
        for (id in installs.keys + owned.keys) {
            if (!seen.add(id) || !EpicProduct.validId(id)) continue
            val entry = item(id)
            val install = entry.install
            val title = entry.metadata?.title ?: install?.title ?: id
            rows += TitleRow(TitleSource.Epic, shared, id, title, install?.directory?.absolutePath.orEmpty(),
                error = if (install?.complete == true) "launcher_required" else "install_incomplete", epic = entry)
        }
        return local.copy(rows = rows, epic = EpicStoreState(launcher, snapshotSize,
            installs.values.count { !it.complete }, records.invalid, accounts, selected, owned.size))
    }

    /** Never use a previously rendered card as authority for a game command. */
    fun resolve(context: Context, title: DirectTitle): EpicClientInfo {
        val shared = prefix(context)
        val executable = EpicClientFiles.launcher(shared)
        if (title.id == CLIENT) return EpicClientInfo(false, executable, null)
        val state = scan(context, TitleScan(emptyList(), emptyList()))
        val found = state.rows.firstOrNull { it.id == title.id }?.epic
            ?: error(uiText(R.string.epic_rescan))
        val product = found.product
        return EpicClientInfo(false, executable, product?.launchUri()?.takeIf { found.install?.complete == true },
            product?.takeIf { found.install == null }, found.install)
    }
}
