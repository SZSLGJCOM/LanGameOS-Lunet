package com.langame.lunet

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.File
import java.io.IOException
import java.io.InputStream

class LocalGameImportTest {
    private fun temp(block: (File) -> Unit) {
        val root = File.createTempFile("lunet-import", "dir").apply { delete(); mkdirs() }
        try {
            block(root)
        } finally {
            root.deleteRecursively()
        }
    }

    private fun File.put(rel: String, text: String): File =
        File(this, rel).apply { parentFile!!.mkdirs(); writeText(text) }

    /** Relative path -> content of every file below [dir]. */
    private fun snapshot(dir: File): Map<String, String> =
        dir.walkTopDown().filter { it.isFile }.associate { it.relativeTo(dir).invariantSeparatorsPath to it.readText() }

    private fun staging(root: File) = root.listFiles()!!.filter { it.name.startsWith(LocalGameImports.STAGING_PREFIX) }

    private fun sourceGame(root: File, name: String = "Hades II", exe: String = "Hades2.exe"): File {
        val game = File(root, "src/$name")
        game.put(exe, "MZ-game")
        game.put("Content/data.pak", "pak")
        File(game, "Empty").mkdirs()
        return game
    }

    @Test
    fun idsFollowTitleLibraryRules() {
        assertEquals("Hades II", DirectTitleIds.fromFolderName("Hades II"))
        assertEquals("a_b_c_d", DirectTitleIds.fromFolderName("a/b\\c:d"))
        assertEquals("hidden", DirectTitleIds.fromFolderName("  .hidden "))
        assertNull(DirectTitleIds.fromFolderName("..."))
        assertNull(DirectTitleIds.fromFolderName("   "))
        val long = DirectTitleIds.fromFolderName("游".repeat(100))!!
        assertTrue(long.toByteArray().size <= DirectTitleIds.MAX_ID_BYTES)
        assertEquals("游".repeat(42), long)
        assertFalse(DirectTitleIds.isValid(LocalGameImports.STAGING_PREFIX + "x"))
        assertEquals("Game (3)", DirectTitleIds.nextFree("Game") { it == "Game" || it == "Game (2)" })
    }

    @Test
    fun epicFoldersMirrorRust() {
        assertEquals(listOf("Hades"), DirectTitleIds.epicFolders("C:\\Program Files\\Epic Games\\Hades\\", ""))
        assertEquals(listOf("Hades", "HadesMandatory"), DirectTitleIds.epicFolders("D:/Games/Hades", "HadesMandatory"))
        // Like Rust, a drive root yields "C:" first (never present in epicDir), then the mandatory name.
        assertEquals(listOf("C:", "Fallback"), DirectTitleIds.epicFolders("C:\\", "Fallback"))
        assertEquals(listOf("Same"), DirectTitleIds.epicFolders("X:\\Same", "Same"))
        assertEquals(emptyList<String>(), DirectTitleIds.epicFolders("", ".."))
    }

    @Test
    fun localImportCopiesTreeAndLeavesSourceAlone() = temp { root ->
        val game = sourceGame(root)
        val before = snapshot(game)
        val gamesDir = File(root, "files/games")
        var lastProgress = 0L
        val result = LocalGameImports.importLocal(FileImportNode(game), gamesDir, progress = { copied, _ -> lastProgress = copied })
        result as LocalGameImportResult.Imported
        assertEquals(DirectTitle(TitleSource.Local, gamesDir, "Hades II"), result.title)
        assertEquals(File(gamesDir, "Hades II"), result.installDir)
        assertEquals(2, result.files)
        assertEquals(10L, result.bytes)
        assertEquals(10L, lastProgress)
        assertFalse(result.replaced)
        assertEquals(before, snapshot(result.installDir))
        assertTrue(File(result.installDir, "Empty").isDirectory)
        assertEquals(before, snapshot(game))
        assertEquals(listOf("Content", "Empty", "Hades2.exe"), game.list()!!.sorted())
        assertTrue(staging(gamesDir).isEmpty())
    }

    @Test
    fun existingTitleIsSkippedReplacedOrKeptBoth() = temp { root ->
        val gamesDir = File(root, "files/games")
        val old = gamesDir.put("Hades II/old.txt", "old")
        val game = sourceGame(root)

        val skipped = LocalGameImports.importLocal(FileImportNode(game), gamesDir)
        assertTrue(skipped is LocalGameImportResult.AlreadyImported)
        assertEquals("old", old.readText())

        val both = LocalGameImports.importLocal(FileImportNode(game), gamesDir, conflict = ImportConflict.KeepBoth)
        assertEquals("Hades II (2)", (both as LocalGameImportResult.Imported).title.id)
        assertEquals("old", old.readText())

        val replaced = LocalGameImports.importLocal(FileImportNode(game), gamesDir, conflict = ImportConflict.Replace)
        replaced as LocalGameImportResult.Imported
        assertTrue(replaced.replaced)
        assertFalse(old.exists())
        assertEquals(snapshot(game), snapshot(replaced.installDir))
        assertTrue(staging(gamesDir).isEmpty())
    }

    @Test
    fun cancelledImportLeavesNothing() = temp { root ->
        val gamesDir = File(root, "files/games")
        var calls = 0
        val result = LocalGameImports.importLocal(FileImportNode(sourceGame(root)), gamesDir, cancel = { ++calls > 4 })
        assertEquals(ImportFailureReason.Cancelled, (result as LocalGameImportResult.Failed).reason)
        assertEquals(emptyList<String>(), gamesDir.list()!!.toList())
    }

    /** A source node backed by memory; [failOpen] makes reading that file fail mid-import. */
    private class Fake(
        override val name: String,
        private val kids: List<Fake>? = null,
        private val data: String = "x",
        private val failOpen: Boolean = false,
    ) : ImportNode {
        override val isDirectory get() = kids != null
        override val size get() = data.length.toLong()
        override fun children(): List<ImportNode> = kids!!
        override fun open(): InputStream = if (failOpen) throw IOException("provider gone") else ByteArrayInputStream(data.toByteArray())
    }

    @Test
    fun readFailureDuringReplaceKeepsOldCopy() = temp { root ->
        val gamesDir = File(root, "files/games")
        val old = gamesDir.put("Game/game.exe", "old")
        val source = Fake("Game", listOf(Fake("a.exe", data = "new"), Fake("b.dat", failOpen = true)))
        val result = LocalGameImports.importLocal(source, gamesDir, conflict = ImportConflict.Replace)
        assertEquals(ImportFailureReason.Io, (result as LocalGameImportResult.Failed).reason)
        assertEquals("old", old.readText())
        assertEquals(listOf("Game"), gamesDir.list()!!.toList())
    }

    @Test
    fun unsafeOrDuplicateNamesAreRefusedBeforeWriting() = temp { root ->
        val gamesDir = File(root, "files/games")
        for (bad in listOf("..", "a/b", "c\\d")) {
            val result = LocalGameImports.importLocal(Fake("Game", listOf(Fake(bad))), gamesDir)
            assertEquals(bad, ImportFailureReason.UnsafeEntry, (result as LocalGameImportResult.Failed).reason)
        }
        val dup = LocalGameImports.importLocal(Fake("Game", listOf(Fake("a"), Fake("a"))), gamesDir)
        assertEquals(ImportFailureReason.UnsafeEntry, (dup as LocalGameImportResult.Failed).reason)
        val empty = LocalGameImports.importLocal(Fake("Game", listOf(Fake("dir", emptyList()))), gamesDir)
        assertEquals(ImportFailureReason.EmptySource, (empty as LocalGameImportResult.Failed).reason)
        val badId = LocalGameImports.importLocal(Fake("Game", listOf(Fake("a"))), gamesDir, id = "../x")
        assertEquals(ImportFailureReason.InvalidId, (badId as LocalGameImportResult.Failed).reason)
        assertEquals(emptyList<String>(), gamesDir.list()!!.toList())
    }

    @Test
    fun nestedImportIsBusy() = temp { root ->
        val gamesDir = File(root, "files/games")
        var inner: LocalGameImportResult? = null
        val outer = LocalGameImports.importLocal(FileImportNode(sourceGame(root)), gamesDir, progress = { _, _ ->
            if (inner == null) inner = LocalGameImports.importLocal(Fake("Other", listOf(Fake("a"))), gamesDir)
        })
        assertTrue(outer is LocalGameImportResult.Imported)
        assertEquals(ImportFailureReason.Busy, (inner as LocalGameImportResult.Failed).reason)
    }

    @Test
    fun recoveryRestoresInterruptedReplaceAndRemovesUncommittedCopy() = temp { root ->
        val gamesDir = File(root, "files/games").apply { mkdirs() }
        // Died after moving the old copy aside, before placing the new one.
        val a = File(gamesDir, LocalGameImports.STAGING_PREFIX + "a")
        a.put("old/0/game.exe", "old")
        a.put("payload/game.exe", "new")
        a.put("journal", "old\told/0\tGame\n")
        // Died right after placing a new title, before the commit mark.
        val b = File(gamesDir, LocalGameImports.STAGING_PREFIX + "b")
        b.put("journal", "new\tpayload\tHalf\n")
        gamesDir.put("Half/x.exe", "half")
        // Committed, only cleanup missing.
        val c = File(gamesDir, LocalGameImports.STAGING_PREFIX + "c")
        c.put("old/0/stale.exe", "stale")
        c.put("journal", "old\told/0\tDone\nnew\tpayload\tDone\ncommitted\n")
        gamesDir.put("Done/new.exe", "done")

        LocalGameImports.recover(gamesDir)

        assertEquals("old", File(gamesDir, "Game/game.exe").readText())
        assertFalse(File(gamesDir, "Half").exists())
        assertEquals("done", File(gamesDir, "Done/new.exe").readText())
        assertEquals(listOf("Done", "Game"), gamesDir.list()!!.sorted())
    }

    // Minimal reader for the test manifests; the app parses with org.json.
    private fun parse(text: String): EpicManifest {
        fun str(key: String) = Regex("\"$key\"\\s*:\\s*\"((?:[^\"\\\\]|\\\\.)*)\"").find(text)?.groupValues?.get(1)?.replace("\\\\", "\\") ?: ""
        fun flag(key: String) = Regex("\"$key\"\\s*:\\s*(true|false)").find(text)?.groupValues?.get(1)?.toBoolean()
        require(text.trim().startsWith("{")) { "not json" }
        return EpicManifest(str("AppName"), str("InstallLocation"), str("MandatoryAppFolderName"),
            flag("bIsIncompleteInstall") ?: false, flag("bIsApplication") != false && flag("bIsExecutable") != false)
    }

    private fun manifest(app: String, location: String, extra: String = "") =
        """{"AppName":"$app","DisplayName":"$app","InstallLocation":"${location.replace("\\", "\\\\")}"$extra}"""

    @Test
    fun epicImportCopiesManifestAndInstallFolderWithoutFollowingWindowsPaths() = temp { root ->
        val src = File(root, "src/Epic")
        src.put("Manifests/A1B2.item", manifest("Hades", "D:\\Epic Games\\Hades"))
        src.put("Manifests/DLC.item", manifest("HadesDlc", "D:\\Epic Games\\Hades", ",\"bIsApplication\":false"))
        src.put("Manifests/C3D4.item", manifest("Other", "D:\\Epic Games\\Other"))
        src.put("Manifests/Broken.item", "not json")
        src.put("Hades/Hades.exe", "MZ")
        src.put("Other/Other.exe", "MZ2")
        val epicDir = File(root, "files/epic")

        val results = LocalGameImports.importEpic(FileImportNode(src), epicDir, ::parse, appNames = setOf("Hades"))
        // Manifest file order: A1B2 (Hades), Broken; C3D4 is filtered out and DLC is not a title.
        assertEquals(2, results.size)
        assertEquals(ImportFailureReason.ManifestInvalid, (results[1] as LocalGameImportResult.Failed).reason)
        val hades = results[0] as LocalGameImportResult.Imported
        assertEquals(DirectTitle(TitleSource.Epic, epicDir, "Hades"), hades.title)
        assertEquals(File(epicDir, "Hades"), hades.installDir)
        assertEquals("MZ", File(epicDir, "Hades/Hades.exe").readText())
        assertEquals(src.resolve("Manifests/A1B2.item").readText(), File(epicDir, "Manifests/A1B2.item").readText())
        assertEquals(listOf("Hades", "Manifests"), epicDir.list()!!.sorted())
        assertEquals(listOf("A1B2.item"), File(epicDir, "Manifests").list()!!.toList())

        val again = LocalGameImports.importEpic(FileImportNode(src), epicDir, ::parse, appNames = setOf("Hades"))
        assertTrue(again.first() is LocalGameImportResult.AlreadyImported)
    }

    @Test
    fun epicImportsLooseItemsIntoTheCanonicalManifestFolder() = temp { root ->
        val src = File(root, "src/Epic")
        val dest = File(root, "dest")
        val item = manifest("Tide", "D:\\Epic Games\\Tide")
        src.put("A.item", item)
        src.put("Tide/Tide.exe", "game")
        val result = LocalGameImports.importEpic(FileImportNode(src), dest, ::parse).single()
        assertTrue(result is LocalGameImportResult.Imported)
        assertEquals(item, File(dest, "Manifests/A.item").readText())
        assertEquals("game", File(dest, "Tide/Tide.exe").readText())
    }

    @Test
    fun epicReplaceSwapsManifestAndFolder() = temp { root ->
        val epicDir = File(root, "files/epic")
        epicDir.put("Manifests/OLD.item", manifest("Hades", "C:\\Games\\Hades"))
        epicDir.put("Hades/stale.exe", "stale")
        val src = File(root, "src/Epic")
        src.put("Manifests/NEW.item", manifest("Hades", "E:\\Hades"))
        src.put("Hades/Hades.exe", "MZ")

        val result = LocalGameImports.importEpic(FileImportNode(src), epicDir, ::parse, conflict = ImportConflict.Replace).single()
        assertTrue((result as LocalGameImportResult.Imported).replaced)
        assertEquals(listOf("NEW.item"), File(epicDir, "Manifests").list()!!.toList())
        assertEquals(listOf("Hades.exe"), File(epicDir, "Hades").list()!!.toList())
        assertTrue(staging(epicDir).isEmpty())
    }

    @Test
    fun epicRefusesIncompleteMissingOrPartialTargets() = temp { root ->
        val epicDir = File(root, "files/epic")
        val src = File(root, "src/Epic")
        src.put("Manifests/A.item", manifest("Half", "C:\\Half", ",\"bIsIncompleteInstall\":true"))
        src.put("Half/h.exe", "MZ")
        src.put("Manifests/B.item", manifest("Gone", "C:\\Gone"))
        src.put("Manifests/C.item", manifest("Taken", "C:\\Taken"))
        src.put("Taken/t.exe", "MZ")
        epicDir.put("Taken/mine.txt", "user")

        val results = LocalGameImports.importEpic(FileImportNode(src), epicDir, ::parse)
        assertEquals(
            listOf(ImportFailureReason.InstallIncomplete, ImportFailureReason.InstallDirMissing, ImportFailureReason.TargetOccupied),
            results.map { (it as LocalGameImportResult.Failed).reason },
        )
        assertEquals("user", File(epicDir, "Taken/mine.txt").readText())
        assertFalse(File(epicDir, "Half").exists())

        val noManifests = LocalGameImports.importEpic(FileImportNode(File(src, "Taken")), epicDir, ::parse).single()
        assertEquals(ImportFailureReason.ManifestInvalid, (noManifests as LocalGameImportResult.Failed).reason)
    }

    @Test
    fun spaceIsCheckedOnTheTargetStorage() = temp { root ->
        val external = File(root, "ext/files/games")
        val internal = File(root, "files/games").apply { mkdirs() }
        val asked = mutableListOf<File>()
        // The "internal disk" has room, the target's storage does not.
        val space: (File) -> Long = { dir ->
            asked += dir
            if (dir.absolutePath.startsWith(internal.absolutePath)) Long.MAX_VALUE else 1L
        }
        val full = LocalGameImports.importLocal(FileImportNode(sourceGame(root)), external, usableSpace = space)
        assertEquals(ImportFailureReason.NoSpace, (full as LocalGameImportResult.Failed).reason)
        assertEquals(listOf(external), asked)
        assertTrue(external.isDirectory) // created before measuring, so its own storage is asked
        assertEquals(emptyList<String>(), external.list()!!.toList())
        assertEquals(emptyList<String>(), internal.list()!!.toList())

        val epicDir = File(root, "ext/files/epic")
        val src = File(root, "src/Epic")
        src.put("Manifests/A.item", manifest("Hades", "C:\\Hades"))
        src.put("Hades/Hades.exe", "MZ")
        asked.clear()
        val epic = LocalGameImports.importEpic(FileImportNode(src), epicDir, ::parse, usableSpace = space).single()
        assertEquals(ImportFailureReason.NoSpace, (epic as LocalGameImportResult.Failed).reason)
        assertEquals(listOf(epicDir), asked)

        val roomy = LocalGameImports.importLocal(FileImportNode(sourceGame(root)), external,
            usableSpace = { 10L + LocalGameImports.SPACE_MARGIN })
        assertTrue(roomy is LocalGameImportResult.Imported)
        assertTrue(staging(external).isEmpty())
    }

    @Test
    fun disappearingTargetDuringScanDoesNotUseParentStorage() = temp { root ->
        val target = File(root, "external/games")
        val folder = FileImportNode(sourceGame(root))
        val source = object : ImportNode by folder {
            override fun children(): List<ImportNode> {
                assertTrue(target.delete())
                return folder.children()
            }
        }
        val result = LocalGameImports.importLocal(source, target) as LocalGameImportResult.Failed
        assertEquals(ImportFailureReason.Io, result.reason)
        assertEquals(LocalGameImports.TARGET_UNAVAILABLE, result.detail)
        assertFalse(target.exists())
    }

    @Test
    fun missingTargetStorageFailsWithoutFallback() = temp { root ->
        val local = LocalGameImports.importLocal(FileImportNode(sourceGame(root)), null)
        local as LocalGameImportResult.Failed
        assertEquals(ImportFailureReason.Io, local.reason)
        assertEquals(LocalGameImports.TARGET_UNAVAILABLE, local.detail)
        val epic = LocalGameImports.importEpic(FileImportNode(root), null, ::parse).single()
        assertEquals(ImportFailureReason.Io, (epic as LocalGameImportResult.Failed).reason)
        assertEquals(listOf("src"), root.list()!!.toList())
    }

    private val fixtureArgs = listOf("-windowed", "C:\\Games\\My \"Best\" Game", "--name=a b", "\$(rm -rf /);`x`", "")

    /** Same bytes as Rust `title_library_tests::ARGS_FILE`, which parses them back to [fixtureArgs]. */
    private val fixtureFile = """{"args":["-windowed","C:\\Games\\My \"Best\" Game","--name=a b","$(rm -rf /);`x`",""]}"""

    @Test
    fun launchArgsFileEncodingMatchesTheRustFixture() {
        assertEquals(fixtureFile, LaunchArgsFile.encode(fixtureArgs))
        assertEquals("{\"args\":[\"a\\tb\",\"c\\u0001\",\"\\n\"]}", LaunchArgsFile.encode(listOf("a\tb", "c\u0001", "\n")))
        assertEquals("{\"args\":[]}", LaunchArgsFile.encode(emptyList()))
        assertTrue(LaunchArgsFile.valid(fixtureArgs))
        assertFalse(LaunchArgsFile.valid(List(33) { "x" }))
        assertFalse(LaunchArgsFile.valid(listOf("a\u0000b")))
        assertFalse(LaunchArgsFile.valid(listOf("汉".repeat(342)))) // 1026 UTF-8 bytes
    }

    @Test
    fun importRecordsLaunchArgsNextToTheGameAndReplacesOrClearsThem() {
        temp { root ->
            val gamesDir = File(root, "games")
            val game = sourceGame(root)
            val id = DirectTitleIds.fromFolderName("Hades II")!!
            val file = File(gamesDir, ".lunet-launch/$id.json")
            assertTrue(LocalGameImports.importLocal(FileImportNode(game), gamesDir, args = fixtureArgs) is LocalGameImportResult.Imported)
            assertEquals(fixtureFile, file.readText())
            assertFalse("nothing is written inside the game folder", File(gamesDir, "$id/.lunet-launch").exists())
            assertEquals(snapshot(game), snapshot(File(gamesDir, id)))
            LocalGameImports.importLocal(FileImportNode(game), gamesDir, conflict = ImportConflict.Replace, args = listOf("-dx11"))
            assertEquals("{\"args\":[\"-dx11\"]}", file.readText())
            LocalGameImports.importLocal(FileImportNode(game), gamesDir, conflict = ImportConflict.Replace)
            assertFalse(file.exists())
            val both = LocalGameImports.importLocal(FileImportNode(game), gamesDir, conflict = ImportConflict.KeepBoth, args = listOf("-x"))
            val bothId = (both as LocalGameImportResult.Imported).title.id
            assertEquals("{\"args\":[\"-x\"]}", File(gamesDir, ".lunet-launch/$bothId.json").readText())
            val skipped = LocalGameImports.importLocal(FileImportNode(game), gamesDir, args = listOf("-y"))
            assertTrue(skipped is LocalGameImportResult.AlreadyImported)
            assertFalse(file.exists())
            assertTrue(staging(gamesDir).isEmpty())
        }
    }

    @Test
    fun aStaleLaunchArgsFileNeverAppliesToANewImport() {
        temp { root ->
            val gamesDir = File(root, "games")
            val id = DirectTitleIds.fromFolderName("Hades II")!!
            gamesDir.put(".lunet-launch/$id.json", "{\"args\":[\"-old\"]}")
            assertTrue(LocalGameImports.importLocal(FileImportNode(sourceGame(root)), gamesDir) is LocalGameImportResult.Imported)
            assertFalse(File(gamesDir, ".lunet-launch/$id.json").exists())
            assertTrue(staging(gamesDir).isEmpty())
        }
    }

    @Test
    fun invalidLaunchArgsAreRefusedBeforeAnythingIsWritten() {
        temp { root ->
            val gamesDir = File(root, "games")
            for (bad in listOf(List(33) { "x" }, listOf("a\u0000b"), listOf("x".repeat(1025)))) {
                val thrown = runCatching { LocalGameImports.importLocal(FileImportNode(sourceGame(root)), gamesDir, args = bad) }
                assertTrue(thrown.exceptionOrNull() is IllegalArgumentException)
            }
            assertFalse(gamesDir.exists())
        }
    }
}
