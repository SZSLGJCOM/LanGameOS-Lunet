package com.langame.lunet

import java.io.File
import java.io.IOException
import java.nio.file.Files
import org.junit.Assert.*
import org.junit.Assume.assumeNoException
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class EpicInstallIndexTest {
    @get:Rule val tmp = TemporaryFolder()
    private val prefix by lazy { tmp.newFolder("prefix").canonicalFile }
    private val drive by lazy { File(prefix, "drive_c") }
    private val manifests by lazy { dir("ProgramData/Epic/EpicGamesLauncher/Data/Manifests") }
    private val log by lazy { File(dir("users/player/AppData/Local/com.epicgames.eglv2"), "installations.jsonl") }
    private val header = """{"version":1,"entries":0}"""
    private val pending = """{"installationId":"123","dir":"C:\\Users\\player\\Epic Games\\City","platform":"Windows","namespace":"ns","itemId":"item","artifactId":"Test","complete":false,"pendingVersion":"1.2","launchExecutable":"City.exe"}"""
    private val done = """{"installationId":"123","dir":"C:\\Users\\player\\Epic Games\\City","platform":"Windows","namespace":"ns","itemId":"item","artifactId":"Test","complete":true,"version":"1.2","launchExecutable":"City.exe","launchCommand":"--ignore-this"}"""

    private fun dir(path: String) = File(drive, path).apply { mkdirs() }
    private fun item(name: String, text: String) = File(manifests, "$name.item").apply { writeText(text) }

    @Test fun legacyRecordsUseRealInstallDirectoriesAndNeverReadArgumentsAsInstructions() {
        val game = dir("Program Files/Epic Games/Sample")
        File(game, "Sample.exe").writeText("data")
        val text = "\uFEFF" + """
            {
                "AppName":"Sample-A","DisplayName":"  示例  ",
                "InstallLocation":"C:\\Program Files\\Epic Games\\Sample\\",
                "LaunchExecutable":".\\Sample.exe","LaunchCommand":"--extra %3A & test",
                "CatalogNamespace":"demo","CatalogItemId":"Ab.123",
                "AppVersionString":"1.0","InstallSize":9876543210,
                "bIsIncompleteInstall":false,"bIsApplication":true,"bIsExecutable":true
            }
        """.trimIndent()
        val source = item("a", text)
        item("duplicate", text.replace("示例", "copy"))
        item("dlc", """{"AppName":"Expansion","bIsExecutable":false}""")
        item("engine", """{"AppName":"Engine","bIsApplication":false}""")
        val result = EpicInstallIndex.scan(prefix)
        assertEquals(0, result.invalid)
        assertEquals(EpicInstall("Sample-A", "示例", "demo", "Ab.123", "1.0", 9876543210L, game, true),
            result.games.single())
        assertEquals(text, source.readText())
        assertEquals("data", File(game, "Sample.exe").readText())
    }

    @Test fun missingOrUnsafeMetadataCannotSupplyProtocolComponents() {
        dir("Games/Test")
        item("first", """{"AppName":"Test","InstallLocation":"C:/Games/Test","CatalogNamespace":"x?query","CatalogItemId":"%3A","InstallSize":-1}""")
        item("second", """{"AppName":"Pending","InstallLocation":"C:/Games/Test","LaunchExecutable":"bin/Game.exe","bIsIncompleteInstall":true}""")
        val rows = EpicInstallIndex.scan(prefix).games.associateBy { it.appName }
        val game = rows.getValue("Test")
        assertTrue(game.complete)
        assertNull(game.namespace)
        assertNull(game.catalogId)
        assertNull(game.size)
        assertFalse(rows.getValue("Pending").complete)
    }

    @Test fun latestInstallationStateWinsOverEarlierRowsAndLegacyCopiesEvenDuringAnUpdate() {
        val game = dir("users/player/Epic Games/City")
        item("old", """{"AppName":"Test","InstallLocation":"C:/users/player/Epic Games/City"}""")
        log.writeText("\uFEFF$header\r\n$pending\r\n")
        val first = EpicInstallIndex.scan(prefix)
        assertEquals(EpicInstall("Test", "City", "ns", "item", "1.2", null, game, false), first.games.single())
        File(game, "City.exe").writeText("data")
        log.appendText("$done\n")
        val second = EpicInstallIndex.scan(prefix)
        assertEquals(first.games.single().copy(complete = true), second.games.single())
        log.appendText(pending.replace("1.2", "1.3"))
        val third = EpicInstallIndex.scan(prefix)
        assertEquals(first.games.single().copy(version = "1.3"), third.games.single())
        assertEquals(0, third.invalid)
    }

    @Test fun requireV1AndDoNotReviveSupersededOrRemovedGames() {
        val game = dir("users/player/Epic Games/City")
        File(game, "City.exe").writeText("data")
        log.writeText("""{"version":2}""" + "\n$done\n")
        assertEquals(EpicInstallScan(emptyList(), 1), EpicInstallIndex.scan(prefix))
        log.writeText("$header\n$done\n" + """{"installationId":"123","complete":false}""")
        assertEquals(EpicInstallScan(emptyList(), 1), EpicInstallIndex.scan(prefix))
        log.writeText("$header\n$done\n" + done.replace("City", "Deleted"))
        assertTrue(EpicInstallIndex.scan(prefix).games.isEmpty())
        log.writeText("$header\n$done\n" + done.replace("123", "456").replace("Test", "Alt") + "\n{")
        val scan = EpicInstallIndex.scan(prefix)
        assertEquals(listOf("Alt", "Test"), scan.games.map { it.appName }.sorted())
        assertEquals(1, scan.invalid)
    }

    @Test fun missingDeclaredProgramKeepsTheGameAvailableForRepairOnlyUntilItReturns() {
        dir("Games/Test")
        dir("users/player/Epic Games/City")
        item("old", """{"AppName":"Old","InstallLocation":"C:/Games/Test","LaunchExecutable":"bin/Test.exe"}""")
        log.writeText("$header\n$done\n")
        val broken = EpicInstallIndex.scan(prefix)
        assertEquals(0, broken.invalid)
        assertEquals(setOf("Old", "Test"), broken.games.map { it.appName }.toSet())
        assertTrue(broken.games.none { it.complete })
        File(dir("Games/Test/bin"), "Test.exe").writeText("restored")
        File(dir("users/player/Epic Games/City"), "City.exe").writeText("restored")
        assertEquals(broken.games.map { it.copy(complete = true) }, EpicInstallIndex.scan(prefix).games)
    }

    @Test fun invalidManifestsCannotEscapeDriveCOrHideAdjacentGames() {
        dir("Games/Test")
        val bad = listOf(
            """{"AppName":"Test","InstallLocation":"Z:\\Games\\Test"}""",
            """{"AppName":"Test","InstallLocation":"C:/Games/../Games/Test"}""",
            """{"AppName":"Test","InstallLocation":"C:/Games/Test\u0000"}""",
            """{"AppName":"Test","InstallLocation":"C:/Games/\ud800"}""",
            """{"AppName":"Test","InstallLocation":"C:/"}""",
            """{"AppName":"Test","InstallLocation":"C:/Games/Test","LaunchExecutable":"../other.exe"}""",
            """{"AppName":"Test","InstallLocation":"C:/Games/Test","bIsIncompleteInstall":"false"}""",
            """{"AppName":"Test","AppName":"Other","InstallLocation":"C:/Games/Test"}""",
            """{"AppName":"X?args","InstallLocation":"C:/Games/Test"}""",
            " ".repeat(1024 * 1024 + 1),
        )
        bad.forEachIndexed { i, text -> item("bad$i", text) }
        item("valid", """{"AppName":"Valid","InstallLocation":"c:/Games/Test"}""")
        val scan = EpicInstallIndex.scan(prefix)
        assertEquals("Valid", scan.games.single().appName)
        assertEquals(bad.size, scan.invalid)
    }

    @Test fun launcherMustBeAPeFileUnderAnActualUserProfile() {
        val user = dir("users/Local Player")
        File(user.parentFile, "file").writeText("ignored")
        val home = dir("users/Local Player/AppData/Local/Epic Games/Launcher")
        val launcher = File(home, "EpicGamesLauncher.exe")
        launcher.writeText("not a PE")
        assertEquals(listOf(user), EpicInstallIndex.userDirs(prefix))
        assertNull(EpicInstallIndex.modernLauncher(prefix))
        launcher.writeBytes(ByteArray(128).apply {
            this[0] = 'M'.code.toByte()
            this[1] = 'Z'.code.toByte()
            this[60] = 64
            this[64] = 'P'.code.toByte()
            this[65] = 'E'.code.toByte()
        })
        assertEquals("C:\\users\\Local Player\\AppData\\Local\\Epic Games\\Launcher\\EpicGamesLauncher.exe",
            EpicInstallIndex.modernLauncher(prefix))
        assertNull(EpicInstallIndex.modernLauncher(tmp.newFolder("other")))
    }

    @Test fun noSymlinkIsFollowedEvenWhenItPointsBackInsideTheDrive() {
        val inside = dir("Games/Real")
        val outside = tmp.newFolder("other")
        val source = File(outside, "record.item").apply {
            writeText("""{"AppName":"Outside","InstallLocation":"C:/Games/Real"}""")
        }
        try {
            Files.createSymbolicLink(File(manifests, "linked.item").toPath(), source.toPath())
            Files.createSymbolicLink(File(dir("users"), "linked").toPath(), outside.toPath())
            Files.createSymbolicLink(File(dir("Games"), "Alias").toPath(), inside.toPath())
            Files.createSymbolicLink(File(inside, "game.exe").toPath(), source.toPath())
        } catch (e: IOException) {
            assumeNoException("Creating symbolic links requires local privileges", e)
        }
        item("alias", """{"AppName":"Alias","InstallLocation":"C:/Games/Alias"}""")
        item("exe", """{"AppName":"LinkedExe","InstallLocation":"C:/Games/Real","LaunchExecutable":"game.exe"}""")
        assertTrue(EpicInstallIndex.userDirs(prefix).isEmpty())
        assertEquals(EpicInstallScan(emptyList(), 3), EpicInstallIndex.scan(prefix))
    }
}
