package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.nio.file.Files

class LocalBatchImportTest {
    private fun tree(vararg files: String): File {
        val root = Files.createTempDirectory("batch").toFile()
        for (f in files) root.resolve(f).apply { requireNotNull(parentFile).mkdirs(); writeBytes(byteArrayOf('M'.code.toByte(), 'Z'.code.toByte(), 1, 2)) }
        return root
    }

    private fun plan(root: File) = LocalBatchImport.plan(FileImportNode(root))

    @Test
    fun aFolderOfGameFoldersIsACollection() {
        val root = tree("Alpha/alpha.exe", "Alpha/data.pak", "Beta/Beta.EXE", "Notes/readme.txt")
        try {
            val p = plan(root) as LocalBatchImport.Plan.Collection
            assertEquals(listOf("Alpha", "Beta"), p.games.map { it.name })
        } finally { root.deleteRecursively() }
    }

    @Test
    fun oneGameStaysOneGame() {
        for (layout in listOf(
            arrayOf("game.exe", "Alpha/alpha.exe", "Beta/beta.exe"), // exe at the top
            arrayOf("Alpha/alpha.exe", "Docs/readme.txt"), // only one game folder
            arrayOf("bin/game.exe", "tools/editor.exe"), // parts of one game
            arrayOf("Game/Binaries/Win64/game.exe"), // nested executable
        )) {
            val root = tree(*layout)
            try { assertEquals(layout.joinToString(), LocalBatchImport.Plan.Single, plan(root)) } finally { root.deleteRecursively() }
        }
    }

    @Test
    fun tooManyGamesIsRefused() {
        val root = tree(*Array(LocalBatchImport.MAX_GAMES + 1) { "G$it/g.exe" })
        try {
            assertEquals(LocalBatchImport.Plan.TooMany(LocalBatchImport.MAX_GAMES + 1), plan(root))
        } finally { root.deleteRecursively() }
    }

    @Test
    fun eachGameIsImportedOnItsOwnAndShadowedOnesAreSkipped() {
        val root = tree("Alpha/alpha.exe", "Beta/beta.exe", "Gamma/gamma.exe")
        val games = Files.createTempDirectory("lib").toFile()
        try {
            val p = plan(root) as LocalBatchImport.Plan.Collection
            val seen = mutableListOf<Int>()
            val r = LocalBatchImport.run(p.games, games, shadowed = { it == "Beta" }, progress = { i, n, _, _ -> assertEquals(3, n); seen += i })
            assertEquals(listOf("Beta"), r.shadowed)
            assertEquals(2, r.results.size)
            assertTrue(r.results.all { it is LocalGameImportResult.Imported })
            assertTrue(games.resolve("Alpha/alpha.exe").isFile)
            assertTrue(games.resolve("Gamma/gamma.exe").isFile)
            assertTrue(!games.resolve("Beta").exists())
            assertTrue(seen.toSet().containsAll(listOf(0, 2)))
            // Again: both are already there, nothing is copied twice.
            val again = LocalBatchImport.run(p.games, games)
            assertEquals(3, again.results.size)
            assertEquals(2, again.results.count { it is LocalGameImportResult.AlreadyImported })
        } finally { root.deleteRecursively(); games.deleteRecursively() }
    }

    @Test
    fun eachSourceUsesItsOwnLibraryAndReusesCopiesOnOtherVolumes() {
        val root = tree("Alpha/alpha.exe", "Beta/beta.exe")
        val phone = Files.createTempDirectory("phone").toFile()
        val card = Files.createTempDirectory("card").toFile()
        try {
            val games = (plan(root) as LocalBatchImport.Plan.Collection).games
            for (source in listOf(TitleSource.Local, TitleSource.Gog)) {
                val target = phone.resolve(source.libraryName)
                val other = card.resolve(source.libraryName)
                other.resolve("Alpha/alpha.exe").apply { parentFile!!.mkdirs(); writeText("existing") }
                val batch = LocalBatchImport.run(games, target, source, listOf(other))
                val existing = batch.results.first() as LocalGameImportResult.AlreadyImported
                val added = batch.results.last() as LocalGameImportResult.Imported
                assertEquals(DirectTitle(source, other, "Alpha"), existing.title)
                assertEquals("existing", existing.installDir.resolve("alpha.exe").readText())
                assertTrue(!target.resolve("Alpha").exists())
                assertEquals(DirectTitle(source, target, "Beta"), added.title)
                assertTrue(target.resolve("Beta/beta.exe").isFile)
                val repeat = LocalBatchImport.run(listOf(games.last()), target, source)
                assertEquals(added.title, (repeat.results.single() as LocalGameImportResult.AlreadyImported).title)
            }
        } finally { root.deleteRecursively(); phone.deleteRecursively(); card.deleteRecursively() }
    }

    @Test
    fun cancelStopsBeforeTheNextGame() {
        val root = tree("Alpha/alpha.exe", "Beta/beta.exe")
        val games = Files.createTempDirectory("lib").toFile()
        try {
            val p = plan(root) as LocalBatchImport.Plan.Collection
            val r = LocalBatchImport.run(p.games, games, cancel = { games.resolve("Alpha/alpha.exe").exists() })
            assertTrue(games.resolve("Alpha/alpha.exe").isFile)
            assertTrue(!games.resolve("Beta").exists())
            assertEquals(1, r.results.size)
            assertTrue(r.cancelled)
        } finally { root.deleteRecursively(); games.deleteRecursively() }
    }
}
