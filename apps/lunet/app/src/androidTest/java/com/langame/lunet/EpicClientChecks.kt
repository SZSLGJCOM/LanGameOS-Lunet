package com.langame.lunet

import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import android.net.Uri
import java.io.File
import java.nio.file.Files
import org.json.JSONObject

/** Exercise the real JNI manifest resolver and one-shot runtime provider without executing Wine,
 * contacting Epic or opening any of the player's component, title or profile directories. */
internal object EpicClientChecks {
    fun run(context: Context): String {
        val scratch = Files.createTempDirectory(context.cacheDir.toPath(), "epic-test-").toFile().canonicalFile
        val isolated = object : ContextWrapper(context) {
            override fun getFilesDir() = scratch
            override fun getNoBackupFilesDir() = scratch
            override fun getSharedPreferences(name: String, mode: Int) =
                context.getSharedPreferences(scratch.name, mode)
        }
        try {
            val dir = File(scratch, "epic")
            val row = DirectTitle(TitleSource.Epic, dir, "Example")
            val manifest = JSONObject().put("AppName", row.id).put("InstallLocation", "D:\\Epic\\Example")
                .put("LaunchExecutable", "Game.exe").put("bCanRunOffline", false)
                .put("CatalogNamespace", "ns").put("CatalogItemId", "item")
            File(dir, "Manifests/test.item").apply { parentFile!!.mkdirs(); writeText(manifest.toString()) }
            val image = ByteArray(128).apply {
                set(0, 'M'.code.toByte()); set(1, 'Z'.code.toByte()); set(60, 64)
                set(64, 'P'.code.toByte()); set(65, 'E'.code.toByte()); set(68, 0x64); set(69, 0x86.toByte())
            }
            File(dir, "Example/Game.exe").apply { parentFile!!.mkdirs(); writeBytes(image) }
            val info = EpicClientInfo.read(isolated, row)
            val url = "com.epicgames.launcher://apps/ns%3Aitem%3AExample?action=launch"
            check(info.executable == null && info.activation == url)
            check(info.download?.installUri() == "com.epicgames.launcher://apps/ns%3Aitem%3AExample?action=install")
            val direct = ComponentManager.titleLibrary(isolated, TitleSource.Epic, dir).getJSONArray("games").getJSONObject(0)
            check(direct.getString("error") == "launcher_required" && !direct.getBoolean("launchable"))
            File(scratch, "components/prefixes/vkcube/drive_c/Program Files (x86)/Epic Games/Launcher/Portal/Binaries/Win64/EpicGamesLauncher.exe")
                .apply { parentFile!!.mkdirs(); writeBytes(image) }
            val installed = EpicClientInfo.read(isolated, row)
            check(installed.executable != null)
            val intent = Intent()
            EpicClientAction.authorize(intent, row, EpicClientAction.Launch(installed))
            val ref = row.copy(epicTicket = requireNotNull(intent.getStringExtra(EpicClientAction.EXTRA)))
            check(runCatching { EpicClientAction.program(context, ref.copy(id = "Other")) }.isFailure)
            check(runCatching { EpicClientAction.program(context, ref.copy(epicTicket = url)) }.isFailure)
            check(EpicClientAction.program(context, ref) == listOf("/opt/lunet/bin/lunet-wine", "start", "/wait", url))
            check(runCatching { EpicClientAction.program(context, ref) }.isFailure)
            val msi = EpicClientFiles.staged(scratch, "epic-install-aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee.msi")
            msi.parentFile!!.mkdirs()
            msi.createNewFile()
            EpicClientAction.authorize(intent, row, EpicClientAction.Install(info, Uri.EMPTY, msi))
            val setup = row.copy(epicTicket = intent.getStringExtra(EpicClientAction.EXTRA))
            check(!setup.isGame && setup.epicTicket?.startsWith(EpicClientAction.INSTALL_TICKET) == true)
            check(EpicClientAction.program(isolated, setup) ==
                listOf("/opt/lunet/bin/lunet-wine", "msiexec", "/i", "Z:\\run\\lunet\\" + msi.name))
            EpicClientAction.cleanup(isolated)
            check(!msi.exists())
            val mono = EpicClientFiles.staged(scratch, "epic-install-bbbbbbbb-bbbb-cccc-dddd-eeeeeeeeeeee.msi")
            check(msi.createNewFile() && mono.createNewFile())
            EpicClientAction.authorize(intent, row, EpicClientAction.Install(info, null, msi, mono = mono))
            val paired = row.copy(epicTicket = intent.getStringExtra(EpicClientAction.EXTRA))
            check(EpicClientAction.program(isolated, paired) == listOf("/opt/lunet/bin/lunet-wine",
                "--lunet-epic-mono", "Z:\\run\\lunet\\" + mono.name,
                "msiexec", "/i", "Z:\\run\\lunet\\" + msi.name))
            EpicClientAction.cleanup(isolated)
            check(!msi.exists() && !mono.exists())
            verifyLocalGame(isolated, image)
            verifyStore(isolated, image)
            verifyIntegrity(scratch)
            return "Epic client catalog, account library, install, update, launch, cloud choice, integrity, Wine argv, cleanup and one-time handoff passed.\n"
        } finally {
            context.deleteSharedPreferences(scratch.name)
            scratch.deleteRecursively()
        }
    }

    private fun verifyIntegrity(scratch: File) {
        val game = File(scratch, "verify")
        val manifest = File(game, ".egstore/0123456789ABCDEF0123456789ABCDEF.manifest")
        check(manifest.parentFile!!.mkdirs())
        manifest.writeText("""
            {"FileManifestList":[{"Filename":"data/game.dat",
            "FileHash":"169153062054071006129106186062037113120080194108156208216157",
            "FileChunkParts":[{"Size":"003000000000"}],"InstallTags":[]}]}
        """.trimIndent())
        fun verify() = EpicVerify.check(game, { true }) { _, _ -> }
        val data = File(game, "data")
        val file = File(data, "game.dat")
        check(verify().missing == 1 && data.mkdir())
        file.writeText("abc")
        check(verify() == EpicVerifyResult(1, 0, 0, 0, null))
        file.writeText("bad")
        check(verify().damaged == 1)
        val outside = File(scratch, "elsewhere")
        check(data.renameTo(outside))
        Files.createSymbolicLink(data.toPath(), outside.toPath())
        try {
            check(verify().issue == EpicVerifyIssue.INVALID)
        } finally {
            Files.delete(data.toPath())
        }
    }

    private fun verifyStore(context: Context, image: ByteArray) {
        val prefix = EpicStore.prefix(context)
        val client = EpicStore.client(context)
        val info = EpicClientInfo.read(context, client)
        check(info.executable != null && info.activation == null)
        // Reproduce Android's filesDir alias even on emulators where both roots are identical.
        val alias = File(context.filesDir, "files-alias")
        Files.createSymbolicLink(alias.toPath(), context.filesDir.toPath())
        try {
            val aliased = object : ContextWrapper(context) { override fun getFilesDir() = alias }
            check(EpicStore.prefix(aliased) == prefix)
            check(EpicClientInfo.read(aliased, EpicStore.client(aliased)) == info)
        } finally {
            Files.delete(alias.toPath())
        }
        fun handoff(title: DirectTitle, action: EpicClientAction): Pair<DirectTitle, List<String>> {
            val intent = Intent()
            EpicClientAction.authorize(intent, title, action)
            val request = title.copy(epicTicket = requireNotNull(intent.getStringExtra(EpicClientAction.EXTRA)))
            val args = EpicClientAction.program(context, request)
            check(runCatching { EpicClientAction.program(context, request) }.isFailure)
            return request to args
        }
        val (account, open) = handoff(client, EpicClientAction.Browse(info))
        check(!account.isGame && open.last() == "com.epicgames.launcher://store/library")
        val user = File(prefix, "drive_c/users/lunet")
        val app = File(user, "AppData/Local/com.epicgames.eglv2")
        val library = File(app, "cache/prod/account/${"a".repeat(32)}/library-cache.json")
        check(library.parentFile!!.mkdirs())
        val item = JSONObject().put("namespaceId", "ns").put("itemId", "item").put("appName", "Alpha")
        val owned = JSONObject().put("owned", true).put("recordType", "APPLICATION")
            .put("title", "Alpha Game").put("appId", item)
        library.writeText(JSONObject().put("schemaVersion", 3).put("items", org.json.JSONArray().put(owned)).toString())
        fun scan() = EpicStore.scan(context, TitleScan(emptyList(), emptyList()))
        val initial = scan()
        check(initial.epic?.owned == 1 && initial.epic?.accounts?.size == 1)
        val title = initial.rows.single().directTitle()
        val uninstalled = EpicClientInfo.read(context, title)
        val (setup, command) = handoff(title, EpicClientAction.Download(uninstalled))
        check(!setup.isGame && command.last() == "com.epicgames.launcher://apps/ns%3Aitem%3AAlpha?action=install")
        val folder = File(user, "Epic Games/Alpha")
        check(folder.mkdirs())
        val log = File(app, "installations.jsonl")
        val record = JSONObject().put("installationId", "B".repeat(32)).put("platform", "Windows")
            .put("dir", "C:\\users\\lunet\\Epic Games\\Alpha").put("complete", false).put("launchExecutable", "Game.exe")
            .put("namespace", "ns").put("itemId", "item").put("artifactId", "Alpha")
        log.writeText("{\"version\":1,\"entries\":0}\n$record\n")
        check(scan().epic?.pending == 1 && EpicClientInfo.read(context, title).download == null)
        File(folder, "Game.exe").writeBytes(image)
        log.appendText(record.put("complete", true).put("version", "1").toString() + "\n")
        val installed = EpicClientInfo.read(context, title)
        val (game, args) = handoff(title, EpicClientAction.Launch(installed, mirror = false))
        check(game.isGame && !game.useSaveMirror && args.last() == "com.epicgames.launcher://apps/ns%3Aitem%3AAlpha?action=launch")
        log.appendText(record.put("complete", false).put("pendingVersion", "2").toString() + "\n")
        check(EpicClientInfo.read(context, title).activation == null)
        check(scan().rows.single().epic?.label == "更新未完成")
        log.appendText(record.put("complete", true).put("version", "2").toString() + "\n")
        check(scan().rows.single().epic?.install?.version == "2")
        val target = File(folder.parentFile, "Alias").toPath()
        Files.createSymbolicLink(target, folder.toPath())
        try {
            val linked = record.put("dir", "C:\\users\\lunet\\Epic Games\\Alias")
            log.appendText("$linked\n")
            check(scan().epic?.invalid == 1 && EpicClientInfo.read(context, title).activation == null)
        } finally {
            Files.delete(target)
        }
        log.delete()
        EpicStore.select(context, EpicStore.HIDDEN)
        check(scan().rows.isEmpty() && runCatching { EpicClientInfo.read(context, title) }.isFailure)
        EpicStore.select(context, initial.epic?.accounts?.single()?.key)
        check(scan().rows.single().id == "Alpha")
        val staged = EpicClientFiles.stage(context.filesDir, image.inputStream(), exe = true) { true }
        val (_, program) = handoff(client, EpicClientAction.Install(info, Uri.EMPTY, staged, exe = true))
        check(program == listOf("/opt/lunet/bin/lunet-wine", "Z:\\run\\lunet\\" + staged.name))
        EpicClientAction.cleanup(context)
        check(!staged.exists())
    }

    private fun verifyLocalGame(context: Context, image: ByteArray) {
        val games = File(context.filesDir, "games")
        val title = DirectTitle(TitleSource.Local, games, "Tide")
        val chosen = File(games, "Tide/Bin/Game.exe")
        check(chosen.parentFile!!.mkdirs())
        chosen.writeBytes(image)
        File(games, "Tide/Tide.exe").writeBytes(image)
        fun scan() = ComponentManager.titleLibrary(context, TitleSource.Local, games).getJSONArray("games").getJSONObject(0)
        check(scan().getString("exe") == "Tide.exe")
        ComponentManager.setLocalExe(context, title, "Bin/Game.exe")
        check(scan().getString("exe") == "Bin/Game.exe")
        check(chosen.delete())
        val missing = scan()
        check(!missing.getBoolean("launchable") && missing.getString("error") == "exe_not_found")
    }
}
