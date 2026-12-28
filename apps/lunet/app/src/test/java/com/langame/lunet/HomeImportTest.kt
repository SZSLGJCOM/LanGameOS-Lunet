package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.nio.file.Files

class HomeImportTest {
    private val external = File("/storage/emulated/0/Android/data/com.langame.lunet/files/games")
    private val externalEpic = File("/storage/emulated/0/Android/data/com.langame.lunet/files/epic")

    private fun row(id: String, dir: File = external, source: TitleSource = TitleSource.Local,
        launchable: Boolean = true, error: String? = null, detail: String? = null) =
        TitleRow(source, dir, id, "Game $id", launchable = launchable, error = error, detail = detail)

    private fun imported(id: String, dir: File = external, source: TitleSource = TitleSource.Local) =
        LocalGameImportResult.Imported(DirectTitle(source, dir, id), File(dir, id), 3, 30L, replaced = false)

    private fun shown(decision: ImportDecision): ImportDecision.Show {
        assertTrue("expected a sheet, got $decision", decision is ImportDecision.Show)
        return decision as ImportDecision.Show
    }

    @Test
    fun unavailableExternalStorageSaysSoWithoutRedirectingToFilesDir() {
        val failed = LocalGameImportResult.Failed(TitleSource.Local, null, ImportFailureReason.Io, LocalGameImports.TARGET_UNAVAILABLE)
        val message = shown(HomeImport.decide(ImportReport(TitleSource.Local, listOf(failed)))).message
        assertEquals(HomeUiText.importFailedTitle, message.title)
        assertEquals(listOf(HomeUiText.importStorageUnavailable), message.lines)
        message.lines.forEach { line ->
            assertFalse(line, line.contains("files/games") || line.contains("内部目录") || line.contains("filesDir"))
        }
    }

    @Test
    fun internalCopyWithTheSameIdIsNotImportedAgain() {
        val filesDir = Files.createTempDirectory("lunet-files").toFile()
        try {
            val internal = HomeImport.internalDir(TitleSource.Local, filesDir)
            assertEquals(File(filesDir, "games"), internal)
            assertFalse(HomeImport.localShadowed("Hollow", internal))
            File(internal, "Hollow").mkdirs()
            assertTrue(HomeImport.localShadowed("Hollow", internal))

            val report = ImportReport(TitleSource.Local, emptyList(), shadowed = listOf("Hollow"))
            val message = shown(HomeImport.decide(report)).message
            assertEquals(HomeUiText.importAlreadyTitle, message.title)
            assertTrue(message.lines.contains(HomeUiText.importInternalBody))
            assertTrue(message.lines.contains(HomeUiText.importGameLabel + "Hollow"))
            assertFalse(message.lines.any { it.contains(internal.absolutePath) })
            assertNull(message.recovery)
        } finally {
            filesDir.deleteRecursively()
        }
    }

    @Test
    fun epicAppNamesAlreadyInternalAreSplitOut() {
        val filesDir = Files.createTempDirectory("lunet-files").toFile()
        try {
            val internal = HomeImport.internalDir(TitleSource.Epic, filesDir)
            val manifests = File(internal, LocalGameImports.EPIC_MANIFESTS).apply { mkdirs() }
            File(manifests, "a.item").writeText("Fortune")
            File(manifests, "b.item").writeText("\uFEFFSalt")
            File(manifests, "notes.txt").writeText("Ignored")
            val ids = HomeImport.epicInternalIds(internal) { it.trim() }
            assertEquals(setOf("Fortune", "Salt"), ids)
            val (allowed, shadowed) = HomeImport.splitEpic(listOf("Fortune", "Moss", "Moss"), ids)
            assertEquals(listOf("Moss"), allowed)
            assertEquals(listOf("Fortune"), shadowed)
        } finally {
            filesDir.deleteRecursively()
        }
    }

    @Test
    fun busyIsExplained() {
        val message = shown(HomeImport.decide(HomeImport.busy(TitleSource.Epic))).message
        assertEquals(HomeUiText.importBusyTitle, message.title)
        assertEquals(listOf(HomeUiText.importBusy), message.lines)
        // The importer's own busy result reads the same.
        val fromImporter = LocalGameImportResult.Failed(TitleSource.Local, null, ImportFailureReason.Busy, "已有导入在进行")
        assertEquals(message, HomeImport.failure(fromImporter))
    }

    @Test
    fun skipOnConflictOffersToStartTheExistingCopyWithoutCopying() {
        val title = DirectTitle(TitleSource.Local, external, "Hollow")
        val already = LocalGameImportResult.AlreadyImported(title, File(external, "Hollow"))
        val scan = TitleScan(listOf(row("Hollow")), emptyList())
        val decision = shown(HomeImport.decide(ImportReport(TitleSource.Local, listOf(already), scan = scan)))
        assertEquals(HomeUiText.importAlreadyTitle, decision.message.title)
        assertTrue(decision.message.lines.contains(HomeUiText.importAlreadyBody))
        assertEquals(title, decision.start?.directTitle())
    }

    @Test
    fun failureShowsReasonAndImporterDetail() {
        val failed = LocalGameImportResult.Failed(TitleSource.Local, "Hollow", ImportFailureReason.NoSpace, "还需要 2.1 GB")
        val message = shown(HomeImport.decide(ImportReport(TitleSource.Local, listOf(failed)))).message
        assertEquals(HomeUiText.importFailedTitle, message.title)
        assertEquals(listOf(HomeUiText.importNoSpace, HomeUiText.importGameLabel + "Hollow", "还需要 2.1 GB"),
            message.lines)
        for (reason in ImportFailureReason.entries) {
            assertTrue(reason.code, HomeImport.reasonLabel(reason).isNotBlank())
        }
        val unexpected = HomeImport.unexpected("boom")
        assertEquals(listOf(HomeUiText.importUnexpected), unexpected.lines)
        assertEquals("boom", unexpected.detail)
        assertEquals(ImportRecovery.Diagnostics, unexpected.recovery)
        assertEquals(ImportRecovery.Storage, message.recovery)
        assertNull(message.detail)
    }

    @Test
    fun successPassesTheRescannedRowToTheNormalLaunchPath() {
        val result = imported("Hollow")
        // The rescan lists an internal row first and the imported external one.
        val scan = TitleScan(listOf(row("Other", File("/data/files/games")), row("Hollow")), emptyList())
        val ready = HomeImport.decide(ImportReport(TitleSource.Local, listOf(result), scan = scan))
        assertTrue(ready is ImportDecision.Start)
        ready as ImportDecision.Start
        assertEquals(result.title, ready.row.directTitle())
        assertEquals(scan.rows.last(), ready.row)
    }

    @Test
    fun notLaunchableAfterImportIsExplainedNotStarted() {
        for ((code, label) in listOf(
            "anti_cheat" to HomeUiText.titleAntiCheat,
            "launcher_required" to HomeUiText.titleLauncherRequired,
            "wine_arch_missing" to HomeUiText.titleWineArch,
        )) {
            val result = imported("Fortune", externalEpic, TitleSource.Epic)
            val scan = TitleScan(listOf(row("Fortune", externalEpic, TitleSource.Epic, launchable = false, error = code, detail = "d")), emptyList())
            val decision = HomeImport.decide(ImportReport(TitleSource.Epic, listOf(result), scan = scan)) as ImportDecision.Blocked
            assertEquals(scan.rows.single(), decision.row)
            assertEquals(HomeUiText.importDoneTitle, decision.title)
            assertEquals(label, HomeTitles.status(decision.row))
            assertEquals("d", decision.row.detail)
            assertFalse(HomeTitles.status(decision.row).contains(HomeUiText.openInSteam))
        }
        // Not in the rescan at all: nothing starts.
        val missing = HomeImport.decide(ImportReport(TitleSource.Local, listOf(imported("Ghost")), scan = TitleScan(emptyList(), emptyList())))
        assertTrue(shown(missing).message.lines.contains(HomeUiText.importNotListed))
        assertEquals(null, shown(missing).start)
        assertEquals(ImportRecovery.Rescan, shown(missing).message.recovery)
    }

    @Test
    fun severalEpicTitlesGetASummary() {
        val results = listOf(
            imported("Moss", externalEpic, TitleSource.Epic),
            LocalGameImportResult.Failed(TitleSource.Epic, "Salt", ImportFailureReason.InstallIncomplete, "Salt 还没有安装完成"),
        )
        val scan = TitleScan(listOf(row("Moss", externalEpic, TitleSource.Epic)), emptyList())
        val decision = shown(HomeImport.decide(ImportReport(TitleSource.Epic, results, shadowed = listOf("Fortune"), scan = scan)))
        assertEquals(HomeUiText.importDoneTitle, decision.message.title)
        assertEquals("已导入 1 个，已在库里 1 个，没能导入 1 个", decision.message.lines[0])
        assertTrue(decision.message.lines.contains("Game Moss：" + HomeUiText.titleReady))
        assertTrue(decision.message.lines.any { it.startsWith("Salt：") && it.contains(HomeUiText.importInstallIncomplete) })
        assertTrue(decision.message.lines.contains("Fortune：" + HomeUiText.importInternalShort))
        assertFalse(decision.message.lines.any { "Salt 还没有安装完成" in it })
        assertEquals("Salt：Salt 还没有安装完成", decision.message.detail)
        assertEquals(null, decision.start)
    }

    @Test
    fun progressAndSummaryFormat() {
        assertEquals(HomeUiText.importing, HomeUiFormat.importProgress(10, 0))
        assertEquals(HomeUiText.importingPrefix + " 42%", HomeUiFormat.importProgress(42, 100))
        assertEquals(HomeUiText.importingPrefix + " 100%", HomeUiFormat.importProgress(500, 100))
        assertEquals("已导入 2 个，已在库里 1 个", HomeUiFormat.importSummary(2, 1, 0))
    }

    @Test
    fun pendingSourceSurvivesRecreation() {
        // Fragment arguments carry the source; a restored fragment does not open a second picker.
        for (source in TitleSource.entries) {
            assertEquals(source, HomeImportPickerState.source(HomeImportPickerState.encode(source)))
        }
        assertEquals(null, HomeImportPickerState.source(null))
        assertTrue(HomeImportPickerState.shouldLaunch(launchedBefore = false))
        assertFalse(HomeImportPickerState.shouldLaunch(launchedBefore = true))
    }

    @Test
    fun pickAfterRecreationReachesTheNewViewOnItsLocalOrEpicPath() {
        val relay = ImportPickRelay<String>()
        val oldView = Any()
        val oldGot = mutableListOf<ImportPick<String>>()
        relay.register(oldView) { oldGot += it }
        // Activity recreated: old view detaches, the result arrives before the new view attaches.
        relay.unregister(oldView)
        for (source in TitleSource.entries) {
            val restored = HomeImportPickerState.source(HomeImportPickerState.encode(source))
            HomeImportPickerState.picked(restored, "content://tree/${source.id}")?.let(relay::deliver)
            assertTrue(relay.hasPending())
            val newView = Any()
            val got = mutableListOf<ImportPick<String>>()
            relay.register(newView) { got += it }
            assertEquals(listOf(ImportPick(source, "content://tree/${source.id}")), got)
            assertFalse(relay.hasPending())
            // A late detach of an older view does not unhook the current one.
            relay.unregister(oldView)
            relay.deliver(ImportPick(source, "again"))
            assertEquals(2, got.size)
            relay.unregister(newView)
        }
        assertTrue(oldGot.isEmpty())
    }

    @Test
    fun attachedViewGetsThePickRightAway() {
        val relay = ImportPickRelay<String>()
        val got = mutableListOf<ImportPick<String>>()
        relay.register(Any()) { got += it }
        relay.deliver(ImportPick(TitleSource.Epic, "content://tree/epic"))
        assertEquals(listOf(ImportPick(TitleSource.Epic, "content://tree/epic")), got)
        assertFalse(relay.hasPending())
    }

    @Test
    fun cancelledPickStartsNoImport() {
        assertEquals(null, HomeImportPickerState.picked<String>(TitleSource.Local, null))
        assertEquals(null, HomeImportPickerState.picked(null, "content://tree/x"))
        val relay = ImportPickRelay<String>()
        HomeImportPickerState.picked<String>(TitleSource.Epic, null)?.let(relay::deliver)
        assertFalse(relay.hasPending())
        val got = mutableListOf<ImportPick<String>>()
        relay.register(Any()) { got += it }
        assertTrue(got.isEmpty())
    }

    private class Recorder : ImportJobListener {
        val progress = mutableListOf<Pair<TitleSource, String>>()
        val cancelling = mutableListOf<Boolean>()
        val finished = mutableListOf<ImportReport>()
        override fun onProgress(source: TitleSource, text: String, cancelling: Boolean) {
            progress += source to text
            this.cancelling += cancelling
        }
        override fun onFinished(result: ImportReport) { finished += result }
    }

    @Test
    fun recreatedViewGetsTheRunningImportProgress() {
        val jobs = ImportJobRelay()
        val oldView = Any()
        val old = Recorder()
        jobs.register(oldView, old)
        assertNotNull(jobs.start(TitleSource.Local, HomeUiText.importing))
        jobs.progress(TitleSource.Local, HomeUiFormat.importProgress(42, 100))
        assertEquals(TitleSource.Local to HomeUiFormat.importProgress(42, 100), old.progress.last())
        // Recreation: the old view detaches, the copy keeps going, the new view attaches.
        jobs.unregister(oldView)
        jobs.progress(TitleSource.Local, HomeUiFormat.importProgress(50, 100))
        val fresh = Recorder()
        jobs.register(Any(), fresh)
        assertEquals(listOf(TitleSource.Local to HomeUiText.importingPrefix + " 50%"), fresh.progress)
        assertEquals(TitleSource.Local, jobs.running)
        // Progress of another source (stale post) is ignored.
        jobs.progress(TitleSource.Epic, "x")
        assertEquals(1, fresh.progress.size)
        assertEquals(2, old.progress.size)
    }

    @Test
    fun resultGoesToTheNewViewNotTheOldOne() {
        val jobs = ImportJobRelay()
        val oldView = Any()
        val old = Recorder()
        jobs.register(oldView, old)
        jobs.start(TitleSource.Epic, HomeUiText.importing)
        jobs.unregister(oldView)
        val newView = Any()
        val fresh = Recorder()
        jobs.register(newView, fresh)
        // The old view detaching late does not unhook the new one.
        jobs.unregister(oldView)
        val report = ImportReport(requireNotNull(jobs.running), emptyList())
        jobs.finish(report)
        assertEquals(listOf(report), fresh.finished)
        assertTrue(old.finished.isEmpty())
        assertEquals(null, jobs.running)
        assertFalse(jobs.hasPending())
    }

    @Test
    fun resultBeforeTheNewViewAttachesWaitsForIt() {
        val jobs = ImportJobRelay()
        val oldView = Any()
        val old = Recorder()
        jobs.register(oldView, old)
        jobs.start(TitleSource.Local, HomeUiText.importing)
        jobs.unregister(oldView)
        val report = ImportReport(requireNotNull(jobs.running), emptyList())
        jobs.finish(report)
        assertTrue(jobs.hasPending())
        assertEquals(null, jobs.running)
        val fresh = Recorder()
        jobs.register(Any(), fresh)
        assertEquals(listOf(report), fresh.finished)
        assertTrue(fresh.progress.isEmpty())
        assertFalse(jobs.hasPending())
        assertTrue(old.finished.isEmpty())
        // A view that left before handling a result routes it again; a job started since keeps running.
        assertNotNull(jobs.start(TitleSource.Epic, HomeUiText.importing))
        val previous = report.copy(shadowed = listOf("Game"))
        jobs.deliver(previous)
        assertEquals(listOf(report, previous), fresh.finished)
        assertEquals(TitleSource.Epic, jobs.running)
    }

    @Test
    fun secondImportWhileRunningIsBusy() {
        val jobs = ImportJobRelay()
        val view = Recorder()
        jobs.register(Any(), view)
        assertNotNull(jobs.start(TitleSource.Local, HomeUiText.importing))
        assertNull(jobs.start(TitleSource.Epic, HomeUiText.importing))
        assertNull(jobs.start(TitleSource.Local, HomeUiText.importing))
        assertEquals(TitleSource.Local, jobs.running)
        val message = shown(HomeImport.decide(HomeImport.busy(TitleSource.Epic))).message
        assertEquals("请等待当前游戏导入完成。", message.lines.single())
        assertNull(message.recovery)
        jobs.finish(ImportReport(TitleSource.Local, emptyList()))
        assertNotNull(jobs.start(TitleSource.Epic, HomeUiText.importing))
    }

    @Test
    fun cancelledImportIsExplainedAndNeverStarts() {
        val landed = imported("Moss", externalEpic, TitleSource.Epic)
        val stopped = LocalGameImportResult.Failed(TitleSource.Epic, null, ImportFailureReason.Cancelled, "导入已取消")
        val scan = TitleScan(listOf(row("Moss", externalEpic, TitleSource.Epic)), emptyList())
        val decision = shown(HomeImport.decide(ImportReport(TitleSource.Epic, listOf(landed, stopped), scan = scan, cancelled = true)))
        assertEquals(HomeUiText.importCancelledTitle, decision.message.title)
        assertEquals(listOf(HomeUiText.importCancelledBody, HomeUiText.importCancelKept, "Game Moss：" + HomeUiText.titleReady),
            decision.message.lines)
        assertNull(decision.start)

        // A single startable title would normally start; after a cancel it does not.
        val single = ImportReport(TitleSource.Local, listOf(imported("Hollow")), scan = TitleScan(listOf(row("Hollow")), emptyList()))
        assertTrue(HomeImport.decide(single) is ImportDecision.Start)
        val late = shown(HomeImport.decide(single.copy(cancelled = true)))
        assertEquals(HomeUiText.importCancelTooLate, late.message.lines.first())
        assertNull(late.start)

        // Cancelled before anything was copied.
        val early = shown(HomeImport.decide(ImportReport(TitleSource.Local, emptyList(), cancelled = true)))
        assertEquals(listOf(HomeUiText.importCancelledBody), early.message.lines)
    }

    @Test
    fun cancellationBetweenCopyAndDeliveryPreventsAutoLaunch() {
        val jobs = ImportJobRelay()
        val view = Recorder()
        jobs.register(this, view)
        val copy = ImportReport(TitleSource.Local, listOf(imported("Game")), scan = TitleScan(listOf(row("Game")), emptyList()))
        assertNotNull(jobs.start(copy.source, HomeUiText.importing))
        assertTrue(HomeImport.decide(copy) is ImportDecision.Start)
        assertTrue(jobs.requestCancel(HomeUiText.importCancelling))
        jobs.finish(copy)
        val received = view.finished.single()
        assertEquals(copy.copy(cancelled = true), received)
        val decision = shown(HomeImport.decide(received))
        assertNull(decision.start)
        assertEquals(HomeUiText.importCancelTooLate, decision.message.lines.first())
        assertNotNull(jobs.start(copy.source, HomeUiText.importing))
        jobs.finish(copy)
        assertTrue(HomeImport.decide(view.finished.last()) is ImportDecision.Start)
    }

    @Test
    fun cancelIsCooperativeAndAllowsANewImport() {
        val jobs = ImportJobRelay()
        val view = Recorder()
        jobs.register(Any(), view)
        val token = jobs.start(TitleSource.Local, HomeUiText.importing)!!
        assertFalse(token.requested)
        assertTrue(jobs.requestCancel(HomeUiText.importCancelling))
        assertTrue(token.requested)
        assertTrue(jobs.cancelling)
        assertEquals(TitleSource.Local to HomeUiText.importCancelling, view.progress.last())
        assertTrue(view.cancelling.last())
        // Still running until the thread reports back: a second cancel or import is refused.
        assertFalse(jobs.requestCancel(HomeUiText.importCancelling))
        assertNull(jobs.start(TitleSource.Epic, HomeUiText.importing))
        // Late progress from the copy does not overwrite 「正在取消…」.
        jobs.progress(TitleSource.Local, HomeUiFormat.importProgress(80, 100))
        assertEquals(HomeUiText.importCancelling, view.progress.last().second)
        val result = ImportReport(requireNotNull(jobs.running), emptyList(), cancelled = true)
        jobs.finish(result)
        assertEquals(listOf(result), view.finished)
        assertNull(jobs.running)
        assertFalse(jobs.cancelling)
        assertFalse(jobs.requestCancel(HomeUiText.importCancelling))
        val next = jobs.start(TitleSource.Epic, HomeUiText.importing)
        assertNotNull(next)
        assertFalse(next!!.requested)
    }

    @Test
    fun recreatedViewCanCancelAndGetsTheResult() {
        val jobs = ImportJobRelay()
        val oldView = Any()
        val old = Recorder()
        jobs.register(oldView, old)
        val token = jobs.start(TitleSource.Epic, HomeUiText.importing)!!
        jobs.unregister(oldView)
        val fresh = Recorder()
        jobs.register(Any(), fresh)
        assertEquals(listOf(false), fresh.cancelling)
        assertTrue(jobs.requestCancel(HomeUiText.importCancelling))
        assertTrue(token.requested)
        assertEquals(listOf(false, true), fresh.cancelling)
        jobs.unregister(oldView)
        val result = ImportReport(requireNotNull(jobs.running), emptyList(), cancelled = true)
        jobs.finish(result)
        assertEquals(listOf(result), fresh.finished)
        assertTrue(old.finished.isEmpty())
        assertEquals(1, old.progress.size)
    }

    @Test
    fun cancelResultBeforeTheNewViewAttachesWaitsForIt() {
        val jobs = ImportJobRelay()
        val oldView = Any()
        jobs.register(oldView, Recorder())
        jobs.start(TitleSource.Local, HomeUiText.importing)
        assertTrue(jobs.requestCancel(HomeUiText.importCancelling))
        jobs.unregister(oldView)
        val result = ImportReport(requireNotNull(jobs.running), emptyList(), cancelled = true)
        jobs.finish(result)
        assertTrue(jobs.hasPending())
        val fresh = Recorder()
        jobs.register(Any(), fresh)
        assertEquals(listOf(result), fresh.finished)
        assertTrue(fresh.progress.isEmpty())
        assertNotNull(jobs.start(TitleSource.Local, HomeUiText.importing))
    }

    private fun temp(block: (File) -> Unit) {
        val root = Files.createTempDirectory("lunet-cancel").toFile()
        try { block(root) } finally { root.deleteRecursively() }
    }

    private fun stagingLeft(dir: File): List<String> =
        dir.listFiles().orEmpty().map { it.name }.filter { it.startsWith(LocalGameImports.STAGING_PREFIX) }

    @Test
    fun cancelledLocalCopyLeavesNoStagingOrPartialGame() = temp { root ->
        val game = File(root, "src/Hollow").apply { mkdirs() }
        repeat(6) { File(game, "data$it.bin").writeBytes(ByteArray(4096) { b -> b.toByte() }) }
        File(game, "Hollow.exe").writeBytes(ByteArray(64))
        val gamesDir = File(root, "games")
        var checks = 0
        val result = LocalGameImports.importLocal(FileImportNode(game), gamesDir, cancel = { ++checks > 10 })
        assertEquals(ImportFailureReason.Cancelled, (result as LocalGameImportResult.Failed).reason)
        assertEquals(emptyList<String>(), stagingLeft(gamesDir))
        assertFalse(File(gamesDir, "Hollow").exists())
        // A later import of the same folder works normally.
        assertTrue(LocalGameImports.importLocal(FileImportNode(game), gamesDir) is LocalGameImportResult.Imported)
    }

    @Test
    fun cancelledEpicImportKeepsFinishedTitlesOnly() = temp { root ->
        val src = File(root, "src").apply { mkdirs() }
        val manifests = File(src, LocalGameImports.EPIC_MANIFESTS).apply { mkdirs() }
        for (name in listOf("A", "B")) {
            File(manifests, "$name.item").writeText("$name|C:\\Games\\Game$name")
            File(src, "Game$name").mkdirs()
            File(src, "Game$name/$name.exe").writeBytes(ByteArray(2048))
        }
        val epicDir = File(root, "epic")
        val parse = { text: String ->
            val (app, location) = text.trim().split('|')
            EpicManifest(app, location, "", incomplete = false, isTitle = true)
        }
        // Cancel as soon as the first title has landed in the library.
        val results = LocalGameImports.importEpic(FileImportNode(src), epicDir, parse, cancel = { File(epicDir, "GameA").exists() })
        assertTrue(results[0] is LocalGameImportResult.Imported)
        assertEquals(ImportFailureReason.Cancelled, (results.last() as LocalGameImportResult.Failed).reason)
        assertTrue(File(epicDir, "GameA/A.exe").isFile)
        assertFalse(File(epicDir, "GameB").exists())
        assertEquals(emptyList<String>(), stagingLeft(epicDir))
        val message = HomeImport.cancelled(ImportReport(TitleSource.Epic, results, cancelled = true))
        assertEquals(HomeUiText.importCancelledBody, message.lines[0])
        assertEquals(HomeUiText.importCancelKept, message.lines[1])
    }

    @Test
    fun crossPageNoticeShowsOnPagesWithoutTheImportButtons() {
        for (page in listOf(HomeSource.Steam, HomeSource.Stream)) {
            val local = HomeImport.notice(page, TitleSource.Local, "正在导入 42%", cancelling = false)
            assertEquals(ImportNotice(HomeSource.Local, HomeUiText.importNoticeLocal, "正在导入 42%", false), local)
            val epic = HomeImport.notice(page, TitleSource.Epic, null, cancelling = false)
            assertEquals(ImportNotice(HomeSource.Epic, HomeUiText.importNoticeEpic, HomeUiText.importing, false), epic)
        }
    }

    @Test
    fun crossPageNoticeSaysCancellingAndHidesWhenIdle() {
        val cancelling = HomeImport.notice(HomeSource.Steam, TitleSource.Epic, "正在导入 80%", cancelling = true)
        assertEquals(HomeSource.Epic, cancelling?.target)
        assertEquals(HomeUiText.importCancelling, cancelling?.detail)
        assertTrue(cancelling!!.cancelling)
        for (page in HomeSource.entries) assertNull(HomeImport.notice(page, null, null, cancelling = false))
    }

    @Test
    fun importPagesDoNotRepeatTheirButtonRowAsANotice() {
        for (page in listOf(HomeSource.Local, HomeSource.Epic)) {
            for (kind in TitleSource.entries) assertNull(HomeImport.notice(page, kind, "正在导入 10%", cancelling = false))
        }
    }

    @Test
    fun noticeFocusIsCancelUntilCancelling() {
        assertEquals(ImportNoticeFocus.Cancel, HomeImport.noticeFocus(cancelling = false))
        assertEquals(ImportNoticeFocus.Progress, HomeImport.noticeFocus(cancelling = true))
    }

    @Test
    fun freshProcessHasNoImportToShow() {
        // After a process death the relay is new: nothing running, nothing pending, no progress pushed.
        val relay = ImportJobRelay()
        var progressCalls = 0
        relay.register(this, object : ImportJobListener {
            override fun onProgress(source: TitleSource, text: String, cancelling: Boolean) { progressCalls++ }
            override fun onFinished(result: ImportReport) { progressCalls++ }
        })
        assertNull(relay.running)
        assertFalse(relay.hasPending())
        assertEquals(0, progressCalls)
        for (page in HomeSource.entries) assertNull(HomeImport.notice(page, relay.running, null, cancelling = false))
    }

    @Test
    fun sweepRunsOncePerProcessAndNeverDuringAnImport() {
        assertTrue(HomeImport.shouldSweep(running = null, alreadySwept = false))
        assertFalse(HomeImport.shouldSweep(running = null, alreadySwept = true))
        assertFalse(HomeImport.shouldSweep(running = TitleSource.Local, alreadySwept = false))
        assertFalse(HomeImport.shouldSweep(running = TitleSource.Epic, alreadySwept = false))
    }

    @Test
    fun leftoverNoteOnlyAfterARealCleanup() {
        assertEquals(HomeUiText.importLeftoverCleaned, HomeImport.leftoverNote(2))
        assertNull(HomeImport.leftoverNote(0))
        assertNull(HomeImport.leftoverNote(null))
    }

    @Test
    fun startupSweepRollsBackLeftoverStagingAndKeepsCommittedGames() {
        val volume = Files.createTempDirectory("lunet-sweep").toFile()
        val games = volume.resolve("games")
        val epic = volume.resolve("epic")
        val gog = volume.resolve("gog")
        try {
            // A finished import: in the library, not in any journal.
            File(games, "kept/game.exe").apply { parentFile?.mkdirs(); writeText("ok") }
            // Died mid-commit: "half" was already moved into the library, the journal is not committed.
            val died = File(games, LocalGameImports.STAGING_PREFIX + "died").apply { mkdirs() }
            File(died, "payload").mkdirs()
            File(died, "journal").writeText("new\tpayload/half\thalf\n")
            File(games, "half/game.exe").apply { parentFile?.mkdirs(); writeText("partial") }
            // Died while copying (nothing placed yet) and one already committed.
            val copying = File(epic, LocalGameImports.STAGING_PREFIX + "copying").apply { mkdirs() }
            File(copying, "journal").writeText("")
            File(copying, "payload/big.pak").apply { parentFile?.mkdirs(); writeText("x") }
            val committed = File(epic, LocalGameImports.STAGING_PREFIX + "done").apply { mkdirs() }
            File(committed, "journal").writeText("committed\n")

            File(gog, "kept/game.exe").apply { parentFile?.mkdirs(); writeText("ok") }
            val partial = File(gog, LocalGameImports.STAGING_PREFIX + "copying").apply { mkdirs() }
            File(partial, "journal").writeText("")

            assertEquals(0, HomeImportSweep.sweep(null))
            assertEquals(4, HomeImportSweep.sweep(volume))
            assertEquals(0, HomeImportSweep.leftovers(gog))
            assertEquals("ok", File(gog, "kept/game.exe").readText())
            assertEquals(0, HomeImportSweep.leftovers(games))
            assertEquals(0, HomeImportSweep.leftovers(epic))
            assertTrue(File(games, "kept/game.exe").isFile)
            assertFalse(File(games, "half").exists())
            // Nothing left: a second sweep cleans nothing (no note).
            assertEquals(0, HomeImportSweep.sweep(volume))
        } finally {
            volume.deleteRecursively()
        }
    }

    @Test
    fun sweepSkipsWhileAnImportHoldsTheLock() {
        val volume = Files.createTempDirectory("lunet-sweep-busy").toFile()
        val games = volume.resolve("games")
        try {
            File(games, LocalGameImports.STAGING_PREFIX + "live").mkdirs()
            val locked = java.util.concurrent.CountDownLatch(1)
            val release = java.util.concurrent.CountDownLatch(1)
            val importThread = Thread {
                HomeImportSweep.lock.lock()
                try { locked.countDown(); release.await() } finally { HomeImportSweep.lock.unlock() }
            }
            importThread.start()
            locked.await()
            val result = HomeImportSweep.sweep(volume)
            release.countDown()
            importThread.join()
            assertNull(result)
            assertEquals(1, HomeImportSweep.leftovers(games))
        } finally {
            volume.deleteRecursively()
        }
    }

    @Test
    fun importButtonsNameTheOtherSourceAndOpenItsPage() {
        val idle = HomeImport.importButton(TitleSource.Local, null, null, cancelling = false)
        assertEquals(ImportButtonState(HomeUiText.importLocal, true, null), idle)
        // Own import: progress line, disabled, as before.
        assertEquals(ImportButtonState("正在导入 42%", false, null),
            HomeImport.importButton(TitleSource.Epic, TitleSource.Epic, "正在导入 42%", cancelling = false))
        // Other source: the same label as the Steam / 串流 strip, enabled, opens that page.
        assertEquals(ImportButtonState("${HomeUiText.importNoticeEpic} 42%", true, HomeSource.Epic),
            HomeImport.importButton(TitleSource.Local, TitleSource.Epic, "正在导入 42%", cancelling = false))
        assertEquals(ImportButtonState("${HomeUiText.importNoticeLocal}…", true, HomeSource.Local),
            HomeImport.importButton(TitleSource.Epic, TitleSource.Local, HomeUiText.importing, cancelling = false))
        assertEquals(ImportButtonState("${HomeUiText.importNoticeLocal} · ${HomeUiText.importCancelling}", true, HomeSource.Local),
            HomeImport.importButton(TitleSource.Epic, TitleSource.Local, "正在导入 10%", cancelling = true))
        assertEquals(HomeUiText.importNoticeEpic, HomeImport.notice(HomeSource.Steam, TitleSource.Epic, null, false)?.title)
        assertEquals(HomeImport.sourceLabel(TitleSource.Local), HomeImport.notice(HomeSource.Stream, TitleSource.Local, null, false)?.title)
    }

    @Test
    fun noticeIsAStopBetweenHeaderAndPageNeverATrap() {
        // Hidden strip: nothing changes.
        for (from in FocusArea.entries) for (dir in FocusDir.entries) {
            assertEquals(NoticeHop.Native, HomeImport.noticeHop(from, dir, noticeShown = false, nativeTo = FocusArea.Header))
        }
        // Entering: ↓ from the header, ↑ off the top of the page.
        assertEquals(NoticeHop.Notice, HomeImport.noticeHop(FocusArea.Header, FocusDir.Down, true, FocusArea.Content))
        assertEquals(NoticeHop.Notice, HomeImport.noticeHop(FocusArea.Content, FocusDir.Up, true, FocusArea.Header))
        assertEquals(NoticeHop.Notice, HomeImport.noticeHop(FocusArea.Content, FocusDir.Up, true, FocusArea.Other))
        // Inside the page (resume / hero / rows / grid) and along the header: native search.
        assertEquals(NoticeHop.Native, HomeImport.noticeHop(FocusArea.Content, FocusDir.Up, true, FocusArea.Content))
        assertEquals(NoticeHop.Native, HomeImport.noticeHop(FocusArea.Content, FocusDir.Down, true, FocusArea.Content))
        assertEquals(NoticeHop.Native, HomeImport.noticeHop(FocusArea.Content, FocusDir.Left, true, FocusArea.Content))
        assertEquals(NoticeHop.Native, HomeImport.noticeHop(FocusArea.Header, FocusDir.Right, true, FocusArea.Header))
        assertEquals(NoticeHop.Native, HomeImport.noticeHop(FocusArea.Header, FocusDir.Down, true, FocusArea.Header))
        // Leaving: ↑ tab, ↓ back, ← / → stay on the strip.
        assertEquals(NoticeHop.Tab, HomeImport.noticeHop(FocusArea.Notice, FocusDir.Up, true, FocusArea.Header))
        assertEquals(NoticeHop.Return, HomeImport.noticeHop(FocusArea.Notice, FocusDir.Down, true, FocusArea.Content))
        assertEquals(NoticeHop.Stay, HomeImport.noticeHop(FocusArea.Notice, FocusDir.Left, true, FocusArea.Other))
        assertEquals(NoticeHop.Stay, HomeImport.noticeHop(FocusArea.Notice, FocusDir.Right, true, FocusArea.Header))
    }

    @Test
    fun leavingOrLosingTheNoticeKeepsFocusSomewhere() {
        assertEquals(NoticeExit.Previous, HomeImport.noticeExit(previousShown = true, defaultShown = true))
        assertEquals(NoticeExit.Default, HomeImport.noticeExit(previousShown = false, defaultShown = true))
        assertEquals(NoticeExit.Tab, HomeImport.noticeExit(previousShown = false, defaultShown = false))
    }
}
