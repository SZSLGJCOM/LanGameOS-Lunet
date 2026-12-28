package com.langame.lunet

import android.content.Context
import android.content.ContextWrapper

/** Check Steam command handoff without starting the client or a game. */
internal object SteamClientChecks {
    fun run(context: Context): String {
        check(SteamClientAction.Install("620").json().getString("appId") == "620")
        check(SteamClientAction.Downloads.json().getString("kind") == "downloads")
        val reference = LocalRuntimeStateProvider.authorizeSteamAction(SteamClientAction.Install("620"))
        check(LocalRuntimeStateProvider.consumeSteamAction(context, "install/620") == null)
        val command = LocalRuntimeStateProvider.consumeSteamAction(context, reference)
        check(command is SteamClientAction.Install && command.appId == "620")
        check(LocalRuntimeStateProvider.consumeSteamAction(context, reference) == null)
        val mailbox = java.nio.file.Files.createTempDirectory(context.filesDir.toPath(), "store-check").toFile()
        val ready = mailbox.resolve("steam-open.ready")
        val message = mailbox.resolve("steam-open.uri")
        try {
            check(!SteamClientChannel.enqueue(mailbox, command))
            ready.writeText("test")
            check(SteamClientChannel.enqueue(mailbox, command))
            check(!SteamClientChannel.enqueue(mailbox, SteamClientAction.Downloads))
            check(message.readText() == "steam://install/620\n")
            check(message.delete())
            check(SteamClientChannel.enqueue(mailbox, SteamClientAction.Downloads))
            check(message.readText() == "steam://open/downloads\n")
        } finally {
            ready.delete()
            message.delete()
            check(mailbox.delete())
        }
        verifyLibrary(context)
        return "Steam library, transfers and one-time command handoff passed.\n"
    }

    private fun verifyLibrary(context: Context) {
        val files = java.nio.file.Files.createTempDirectory(context.cacheDir.toPath(), "steam-library").toFile()
        val isolated = object : ContextWrapper(context) {
            override fun getFilesDir() = files
        }
        try {
            val steam = files.resolve("steam")
            val apps = steam.resolve("steamapps").apply { check(mkdirs()) }
            val account = steam.resolve("config/loginusers.vdf")
            check(requireNotNull(account.parentFile).mkdir())
            account.writeText("""users { 76561198000000001 { MostRecent 1 PersonaName Tide } }""")
            apps.resolve("appmanifest_101.acf").writeText(
                """AppState { appid 101 name Tide StateFlags 4 installdir Tide LastUpdated 1700000000 buildid 1234 }"""
            )
            val manifest = apps.resolve("appmanifest_102.acf")
            manifest.writeText("""AppState { appid 102 StateFlags 1026 BytesDownloaded 2500000000 BytesToDownload 5000000000 }""")
            val root = TitleLibraryLocations.existing(TitleLibraryLocations.steam(files, null)).single()
            val snapshot = ComponentManager.steamLibrary(isolated, root)
            val game = snapshot.games.single()
            check(game.appId == "101" && game.steamDir == steam.absolutePath && game.title == "Tide")
            check(game.lastUpdatedSeconds == 1_700_000_000L && game.localCoverPath == null)
            check(snapshot.account?.personaName == "Tide")
            check(snapshot.downloads.single().percent == 50 && !snapshot.downloads.single().installed)
            check(ComponentManager.steamBuild(isolated, root, "101") == 1234L)
            manifest.writeText("""AppState { appid 102 StateFlags 1030 BytesStaged 240 BytesToStage 800 }""")
            val poll = ComponentManager.steamLibrary(isolated, root, transfersOnly = true)
            check(poll.games.isEmpty() && poll.account == null)
            check(poll.downloads.single().installed && poll.downloads.single().percent == 30)
        } finally {
            check(files.deleteRecursively())
        }
    }
}
