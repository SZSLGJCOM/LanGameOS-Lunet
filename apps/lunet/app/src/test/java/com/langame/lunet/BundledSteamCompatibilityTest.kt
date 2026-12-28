package com.langame.lunet

import java.io.File
import java.util.Locale
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class BundledSteamCompatibilityTest {
    private val main = listOf(File("src/main"), File("app/src/main")).first { it.isDirectory }
    private val asset = File(main, "assets/${BundledSteamCompatibility.ASSET}")
        .inputStream().use { CommunityLibrary.read(it) }
    private val records = BundledSteamCompatibility.parse(asset)

    @Test fun observationsAreBoundToVerifiedBuildsAndExistingLaunchChoices() {
        assertEquals(24532539L, records.getValue("3478050").buildId)
        assertEquals(26288945L, records.getValue("4148240").buildId)
        assertTrue(records.getValue("3478050").controls.contains("右摇杆"))
        assertTrue(records.getValue("4148240").controls.contains("方向键"))
        val table = MiniJson.parse(File(main, "res/raw/steam_compatibility.json").readText(), strict = true) as Map<*, *>
        val tools = table["games"] as Map<*, *>
        for (id in records.keys) {
            val tool = tools[id] as String?
            assertTrue(SteamProtonPlan.recommended(SteamProtonMode.Auto, tool))
            assertFalse(SteamProtonPlan.recommended(SteamProtonMode.Original, tool))
        }
        // A Proton recommendation alone is not an observation of a particular game build.
        assertEquals(SteamProtonTool.Mobile.id, tools["1384160"])
        assertNull(records["1384160"])
        assertNull(records["570"])
    }

    @Test fun lostCastle2UsesSteamProtonUnlessTheUserRestoresDirectLaunch() {
        val table = MiniJson.parse(File(main, "res/raw/steam_compatibility.json").readText(), strict = true) as Map<*, *>
        val tool = (table["games"] as Map<*, *>)["2445690"] as String?
        assertTrue(SteamProtonPlan.recommended(SteamProtonMode.Auto, tool))
        assertFalse(SteamProtonPlan.recommended(SteamProtonMode.Original, tool))
    }

    @Test fun k50CombatDoesNotInheritMenuOnlyOrFullLevelClaims() {
        val record = records.getValue("2445690")
        val observed = record.review(27646781L, "MT6983", "14", "22011211C")
        assertTrue(observed.summary.contains("新手战斗"))
        assertTrue(observed.summary.contains("营地读档"))
        assertTrue(observed.details.contains("同次启动内读档"))
        assertTrue(observed.details.contains("X 连击"))
        assertTrue(observed.details.contains("未测试实体手柄、完整关卡"))
        assertTrue(observed.details.contains("PanVK 26.3.1-3 WSI"))
        assertTrue(observed.details.contains("1795447101"))
        assertFalse(observed.details.contains("仅验证菜单"))
        assertFalse(observed.details.contains("视频菜单"))
        assertTrue(record.review(26478714L, "MT6983", "14", "22011211C").summary.contains("仅供参考"))
        assertTrue(record.review(27646781L, "MT6983", "14", "22011211").summary.contains("仅供参考"))
    }

    @Test fun matchesAndroidModelCodeAndKeepsReadableDeviceName() {
        val record = records.getValue("3478050")
        val observed = record.review(24532539L, "SM8850", "17", "M098FE")
        assertTrue(observed.summary.contains("仅覆盖菜单"))
        assertTrue(observed.details.contains("K100 Pro Max"))
        assertTrue(observed.details.contains("视频主菜单"))
        assertFalse(observed.details.contains("营地读档"))
    }

    @Test fun evenAnExactDeviceMatchIsLimitedToMenuInput() {
        val review = records.getValue("4148240").review(26288945L, "SM8850", "17", "K100 Pro Max")
        assertTrue(review.summary.contains("仅覆盖菜单"))
        assertTrue(review.details.contains("另行核对"))
        assertTrue(review.details.contains("Turnip 26.2.99"))
        assertTrue(review.details.contains("Proton 11.0-3 ARM64"))
        assertTrue(review.details.contains("未测试实体手柄"))
        assertFalse(review.details.contains("可玩"))
    }

    @Test fun unknownOrDifferentConditionsCannotBeReportedAsThisDevice() {
        val record = records.getValue("3478050")
        for (review in listOf(
            record.review(null, "SM8850", "17", "K100 Pro Max"),
            record.review(26288945L, "SM8850", "17", "K100 Pro Max"),
            record.review(24532539L, null, "17", "K100 Pro Max"),
            record.review(24532539L, "SM8750", "17", "K100 Pro Max"),
            record.review(24532539L, "SM8850", "16", "K100 Pro Max"),
            record.review(24532539L, "SM8850", "17", "K100 Pro"),
        )) {
            assertTrue(review.summary.contains("仅供参考"))
            assertTrue(review.details.contains("本机组合未验证"))
        }
    }

    @Test fun controlNotesFollowTheInterfaceAndLegacyRecordsKeepTheirOriginalNotes() {
        val record = records.getValue("2445690")
        assertEquals(record.controls, record.controlsFor(Locale.SIMPLIFIED_CHINESE))
        assertTrue(record.controlsFor(Locale.US).contains("reloaded at camp"))
        assertTrue(records.getValue("3478050").controlsFor(Locale.UK).contains("right stick"))
        assertTrue(records.getValue("4148240").controlsFor(Locale.ENGLISH).contains("D-pad"))
        val legacy = asset.replace(Regex(""",\s*"controlsEn":\s*"[^"]*""""), "")
        val earlier = BundledSteamCompatibility.parse(legacy).getValue("2445690")
        assertEquals(record.controls, earlier.controlsFor(Locale.US))
    }

    @Test fun rejectsUnknownSchemaDuplicateIdentityExpandedScopeOrExecutableOptions() {
        for (invalid in listOf(
            asset.replace("\"schema\": 1", "\"schema\": 2"),
            asset.replace("3478050", "4148240"),
            asset.replace("3478050", "03478050"),
            asset.replace("24532539", "-1"),
            asset.replace("M098FE", " "),
            asset.replace("menu-input", "playable"),
            asset.replace("\"controls\":", "\"env\": {}, \"controls\":"),
            asset.replace("\"controlsEn\": \"", "\"controlsEn\": \"" + "x".repeat(161)),
            asset.replace("\"controlsEn\": \"", "\"controlsEn\": \"\\n"),
        )) {
            assertThrows(IllegalArgumentException::class.java) { BundledSteamCompatibility.parse(invalid) }
        }
    }
}
