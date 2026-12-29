package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.net.InetAddress

class SteamStartupTest {
    @get:Rule val tmp = TemporaryFolder()

    private fun log(name: String) = tmp.root.resolve("logs/$name.txt").also { requireNotNull(it.parentFile).mkdirs() }
    private fun start() = SteamStartup(tmp.root)
    private val present = "first_present=1 first_present_ms=339 usable_present=1"

    @Test fun steamApiCandidatesStayWithinThePublicIpv4AnswersAndHaveABoundedFanout() {
        val answers = listOf("0.0.0.0", "127.0.0.1", "192.168.1.1", "169.254.1.1", "::1", "224.0.0.1",
            "192.0.2.3", "192.0.2.3", "192.0.2.1", "192.0.2.2", "192.0.2.4").map(InetAddress::getByName)
        assertEquals(listOf("192.0.2.3", "192.0.2.1", "192.0.2.2"),
            SteamApiRoute.candidates(answers.toTypedArray()).map { it.hostAddress })
    }

    @Test fun k50UpdateRestartAndAutoLoginKeepTheCoverUntilTheMainWindow() {
        val bootstrap = log("bootstrap_log")
        val login = log("steamui_login")
        val html = log("steamui_html")
        // These files survive both app and Steam restarts.
        html.writeText("CreateMainWindow: UIMode: -1\n")
        login.writeText("SetLoginState: WelcomeDialog - OK\n")
        bootstrap.writeText("Downloading update (1 of 10 KB)...\n")
        val start = start()
        val policy = SessionTakeoverPolicy("Steam", waitsForUsablePresent = true)
        fun step(time: Long, label: String, percent: Int? = null) {
            val state = policy.observe(present, start.poll(time, present))
            assertFalse(state.handOver)
            assertTrue(state.canShowSteam)
            assertEquals(label, state.label)
            assertEquals(percent, state.percent)
        }
        bootstrap.appendText("[2026-12-12 06:38:13] Startup - updater built\nChecking for available updates...\n")
        step(2_077, HomeUiText.takeoverSteamCheck)
        bootstrap.appendText("Downloading update (123661 of 216959 KB)...\r\n")
        step(15_000, HomeUiText.takeoverSteamDownload, 56)
        bootstrap.appendText("Download complete.\nInstalling update...\nExtracting package...\n")
        step(24_000, HomeUiText.takeoverSteamExtract)
        bootstrap.appendText("Installing update...\n")
        step(43_000, HomeUiText.takeoverSteamInstall)
        bootstrap.appendText("Cleaning up...\nUpdate complete, launching Steam...\nShutdown\n")
        step(55_000, HomeUiText.takeoverSteamRestart)
        bootstrap.appendText("Startup - updater built\nVerifying installation...\n")
        step(57_000, HomeUiText.takeoverSteamVerify)
        bootstrap.appendText("Verification complete\n")
        step(58_000, HomeUiText.takeoverSteam)
        login.appendText("[ None ] SetLoginState: WaitingForNetwork - OK\n")
        step(59_000, HomeUiText.takeoverSteamNetwork)
        login.appendText("[ WaitingForNetwork ] SetLoginState: WaitingForServerResponse - OK\n")
        html.appendText("BrowserReady: handle:131073\n")
        step(70_000, HomeUiText.takeoverSteamLogin)
        step(76_000, HomeUiText.takeoverSteamServer)
        login.appendText("SetLoginState: WaitingForLibraryReady - OK\n")
        step(81_000, HomeUiText.takeoverSteamLibrary)
        login.appendText("SetLoginState: Success - OK\n")
        step(85_000, HomeUiText.takeoverSteamBigPicture)
        html.appendText("CreateMainWindow: UIMode: -1\n")
        assertTrue(policy.observe(present, start.poll(89_000, present)).handOver)
        bootstrap.appendText("Checking for available updates...\n")
        assertNull(start.poll(120_000, present))
    }

    @Test fun singleUpdateCheckRemainsCoveredAcrossSteamNetworkRetry() {
        val bootstrap = log("bootstrap_log")
        val start = start()
        val policy = SessionTakeoverPolicy("Steam", waitsForUsablePresent = true)
        bootstrap.appendText("Startup - updater built\nVerification complete\nChecking for available update...\n")
        assertEquals(SteamStartup.Phase.Checking, start.poll(0, present)?.phase)
        bootstrap.appendText("Error: Download failed: http error 0\n")
        val retry = policy.observe(present, start.poll(8_500, present))
        assertFalse(retry.handOver)
        assertTrue(retry.canShowSteam)
        bootstrap.appendText("Startup - updater built\nManifest download: send request\n")
        assertEquals(SteamStartup.Phase.Checking, start.poll(9_000, present)?.phase)
        bootstrap.appendText("Downloading update (39,153 of 355,045 KB)...\n")
        val update = start.poll(14_000, present)
        assertEquals(SteamStartup.Phase.Downloading, update?.phase)
        assertEquals(11, update?.percent)
        bootstrap.appendText("Fatal Error: Update stopped\n")
        assertTrue(policy.observe(present, start.poll(15_000, present)).handOver)
    }

    @Test fun loginPromptsFailuresAndManualRevealDoNotTrapThePlayer() {
        val login = log("steamui_login")
        for (event in listOf("WelcomeDialog - OK", "WaitingForCredentials - OK", "Unknown - Failed")) {
            val start = start()
            login.appendText("SetLoginState: $event\n")
            assertNull(start.poll(2000, present))
        }
        val start = start()
        login.appendText("SetLoginState: WaitingForNetwork - OK\n")
        val progress = start.poll(3_000, present)
        val policy = SessionTakeoverPolicy("Steam", waitsForUsablePresent = true)
        assertFalse(policy.observe("first_present=1 usable_present=0", progress).canShowSteam)
        assertFalse(policy.observe("$present launch_error=steam_client_crashed", progress).canShowSteam)
        start.dismiss()
        assertTrue(policy.observe(present, start.poll(3_500, present)).handOver)
        assertTrue(SessionTakeoverPolicy("direct").observe(present, progress).handOver)
    }

    @Test fun credentialsAreDetectedAfterHandoverAndClearedWhenTheFormCloses() {
        val login = log("steamui_login")
        login.writeText("SetLoginState: WaitingForCredentials - OK\n")
        val startup = start()
        startup.dismiss()
        assertNull(startup.poll(1000, present))
        assertFalse(startup.waitingForCredentials)
        login.appendText("SetLoginState: WelcomeDialog - OK\nSetLoginState: WaitingForCredentials -")
        assertNull(startup.poll(1500, present))
        assertFalse(startup.waitingForCredentials)
        login.appendText(" OK\n")
        assertNull(startup.poll(2000, present))
        assertTrue(startup.waitingForCredentials)
        login.appendText("SetLoginState: WaitingForServerResponse - OK\n")
        assertNull(startup.poll(2500, present))
        assertFalse(startup.waitingForCredentials)
        login.appendText("SetLoginState: WaitingForCredentials - OK\n")
        startup.poll(3000, present)
        assertTrue(startup.waitingForCredentials)
        login.appendText("SetLoginState: Success - OK\n")
        assertNull(startup.poll(3500, present))
        assertFalse(startup.waitingForCredentials)
    }

    @Test fun installingToolsCanAskForLoginWithoutTakingOverTheSteamWindow() {
        val login = log("steamui_login")
        val startup = SteamStartup(tmp.root, "2445690", SteamProtonTool.Mobile)
        assertNull(startup.clientDir)
        login.appendText("SetLoginState: WaitingForNetwork - OK\n")
        assertNull(startup.poll(1000, present))
        login.appendText("SetLoginState: WaitingForCredentials - OK\n")
        assertNull(startup.poll(1500, present))
        assertTrue(startup.waitingForCredentials)
    }

    @Test fun completedSetupRequiresAFreshShortLivedValveLaunchAndIsConsumedOnce() {
        val console = log("console_log")
        val launch = "Game process added : AppID 2445690 '/opt/steam/steamapps/common/SteamLinuxRuntime_4-arm64'\n"
        val exit = "Game process removed: AppID 2445690 game\n"
        console.writeText(launch + exit)
        fun setup() = SteamStartup(tmp.root, "2445690", SteamProtonTool.Mobile)
        val fresh = setup()
        fresh.poll(0, present)
        assertNull(fresh.takeSetup())
        console.appendText(launch + exit)
        fresh.poll(500, present)
        assertEquals(SteamStartup.Setup(tmp.root, "2445690", SteamProtonTool.Mobile), fresh.takeSetup())
        assertNull(fresh.takeSetup())
        val playing = setup()
        val longRunning = setup()
        console.appendText(launch)
        playing.poll(1000, "$present running frames=2 path=host-export ok")
        longRunning.poll(1000, present)
        console.appendText(exit)
        playing.poll(2000, present)
        longRunning.poll(20000, present)
        assertNull(playing.takeSetup())
        assertNull(longRunning.takeSetup())
        val unrelated = setup()
        console.appendText(launch.replace("2445690", "570") + exit)
        unrelated.poll(21000, present)
        assertNull(unrelated.takeSetup())
    }

    @Test fun bothEntrypointsResumeOnlyTheFirstVerifiedDefaultSetup() {
        val console = log("console_log")
        val added = "Game process added : AppID 4321 '/opt/steam/steamapps/common/SteamLinuxRuntime_4-arm64'\n"
        val exited = "Game process removed: AppID 4321 game\n"
        console.writeText(added + exited)
        for (game in listOf(null, "4321")) {
            val checked = mutableListOf<String>()
            val startup = SteamStartup(tmp.root, game) { checked.add(it) }
            startup.dismiss()
            startup.poll(0, present)
            assertNull(startup.takeSetup())
            console.appendText(added)
            startup.poll(1200, present)
            assertTrue(checked.isEmpty())
            console.appendText(exited)
            startup.poll(1500, present)
            assertEquals(listOf("4321"), checked)
            assertEquals(SteamStartup.Setup(tmp.root, "4321", SteamProtonTool.Mobile, inherited = true),
                startup.takeSetup())
            console.appendText(added + exited)
            startup.poll(3000, present)
            assertNull(startup.takeSetup())
        }
    }

    @Test fun automaticSetupDoesNotRestartAnotherGameManualToolOrRenderedGame() {
        val console = log("console_log")
        val added = "Game process added : AppID 4321 SteamLinuxRuntime_4-arm64\n"
        val exited = "Game process removed: AppID 4321 game\n"
        fun start(game: String? = null) = SteamStartup(tmp.root, game) { error("Unexpected resume") }
        val wrongGame = start("42")
        val manual = SteamStartup(tmp.root) { false }
        val rendered = start()
        console.writeText(added)
        rendered.poll(0, "$present running frames=2 path=host-export ok")
        console.appendText(exited)
        wrongGame.poll(500, present)
        manual.poll(500, present)
        rendered.poll(500, present)
        val overlapping = start()
        console.appendText(added + added.replace("4321", "123") + exited)
        overlapping.poll(500, present)
        val helper = start()
        console.appendText(added.replace("4321", "0") + exited)
        helper.poll(500, present)
        for (startup in listOf(wrongGame, manual, rendered, overlapping, helper)) assertNull(startup.takeSetup())
    }

    @Test fun aGameFrameRestoresGameKeysEvenIfSteamSkippedTheLoginResult() {
        val login = log("steamui_login")
        val startup = SteamStartup(tmp.root, "42")
        login.appendText("SetLoginState: WaitingForCredentials - OK\n")
        assertNull(startup.poll(1000, present))
        assertTrue(startup.waitingForCredentials)
        assertNull(startup.poll(2000, "steam running frames=1 path=host-export $present"))
        assertFalse(startup.waitingForCredentials)
    }

    @Test fun protonGameWaitsPastTheSteamWindowAndProcessCreationForAGameFrame() {
        val console = log("console_log")
        console.writeText("Game process removed: AppID 2445690 old\n")
        val start = SteamStartup(tmp.root, "2445690")
        assertNull(start.clientDir)
        assertEquals(tmp.root, SteamStartup(tmp.root).clientDir)
        val policy = SessionTakeoverPolicy(HomeUiText.takeoverGame, waitsForUsablePresent = true)
        val desktop = "$present running frames=90 dmabuf=0 path=gpu why=dmabuf-egl"
        val action = "GameAction [AppID 2445690, ActionID 1] : LaunchApp"
        log("steamui_login").appendText("SetLoginState: Success - OK\n")
        log("steamui_html").appendText("CreateMainWindow: UIMode: 0\n")
        console.appendText("Game process removed: AppID 24456901 other\n")
        val state = policy.observe(desktop, start.poll(9_000, desktop))
        assertFalse(state.handOver)
        assertTrue(state.canShowSteam)
        assertEquals(HomeUiText.takeoverGame, state.label)
        console.appendText("$action waiting for user response to CreatingProcess\n")
        assertEquals(SteamStartup.Phase.GameResponse, start.poll(21_000, desktop)?.phase)
        console.appendText("$action changed task to Completed with \"\"\n")
        assertFalse(policy.observe(desktop, start.poll(21_300, desktop)).handOver)
        assertFalse(policy.observe(desktop, start.poll(31_000, desktop)).handOver)
        val game = "$present running frames=178 dmabuf=5 path=host-export why=host-export-submit"
        assertTrue(policy.observe(game, start.poll(32_000, game)).handOver)
        assertNull(start.poll(32_100, desktop))
    }

    @Test fun slowShaderCheckIsNotReplacedOrExtendedByBackgroundClientUpdates() {
        val start = SteamStartup(tmp.root, "2445690")
        log("console_log").appendText(
            "GameAction [AppID 2445690, ActionID 1] : LaunchApp changed task to CheckShaderDepotManifest\n")
        assertEquals(SteamStartup.Phase.ShaderCheck, start.poll(68_000, present)?.phase)
        log("bootstrap_log").appendText("Checking for available updates...\n")
        assertEquals(SteamStartup.Phase.ShaderCheck, start.poll(123_000, present)?.phase)
        assertEquals(HomeUiText.takeoverShaderCheck, start.poll(145_000, present)?.phase?.label)
        assertNull(start.poll(188_000, present))
    }

    @Test fun gameLaunchLeavesLoginChoicesEarlyExitsAndOtherRenderersReachable() {
        val login = log("steamui_login")
        val console = log("console_log")
        val action = "GameAction [AppID 620, ActionID 1] : LaunchApp"
        val credentials = SteamStartup(tmp.root, "620")
        login.appendText("SetLoginState: WaitingForCredentials - OK\n")
        assertNull(credentials.poll(100, present))
        val choice = SteamStartup(tmp.root, "620")
        console.appendText("$action waiting for user response to ShowLaunchOption\n")
        assertEquals(SteamStartup.Phase.GameResponse, choice.poll(100, present)?.phase)
        assertNull(choice.poll(2_100, present))
        val exited = SteamStartup(tmp.root, "620")
        console.appendText("Game process removed: AppID 620 game\n")
        assertNull(exited.poll(100, present))
        val other = SteamStartup(tmp.root, "620")
        console.appendText("$action changed task to Completed\n")
        assertEquals(SteamStartup.Phase.GameProcess, other.poll(100, present)?.phase)
        assertNull(other.poll(15_100, present))
        val manual = SteamStartup(tmp.root, "620")
        manual.dismiss()
        assertNull(manual.poll(100, present))
    }

    @Test fun fragmentedAndRotatedLogsDoNotLeakStaleProgressOrInventAPercent() {
        val file = log("bootstrap_log")
        file.writeText("Downloading update (99 of 100 KB)...\n".repeat(100))
        val start = start()
        assertNull(start.poll(0, null))
        file.appendText("Downloading update (25 of ")
        assertNull(start.poll(100, present)?.percent)
        file.appendText("100 KB)...\r\n")
        assertEquals(25, start.poll(200, present)?.percent)
        file.writeText("Downloading update (0 of 0 KB)...\n")
        assertNull(start.poll(300, present)?.percent)
        assertTrue(file.renameTo(tmp.root.resolve("previous.txt")))
        file.writeText("Extracting package...\n" + "unrelated text\n".repeat(10))
        assertEquals(SteamStartup.Phase.Extracting, start.poll(400, present)?.phase)
        assertNull(start.poll(66_000, present))
    }

    @Test fun missingLogsAndReattachmentAreBounded() {
        val start = start()
        assertNull(start.poll(9000, null))
        val first = start.poll(10_000, present)
        val policy = SessionTakeoverPolicy("Steam", waitsForUsablePresent = true)
        policy.resumeExisting()
        assertFalse(policy.observe(present, first).handOver)
        assertTrue(policy.observe(present, start.poll(12_000, present)).handOver)
    }
}
