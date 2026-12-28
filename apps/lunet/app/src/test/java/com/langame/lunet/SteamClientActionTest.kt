package com.langame.lunet

import org.junit.Assert.*
import org.junit.Test

class SteamClientActionTest {
    @Test fun controllerConfigurationsAreBoundToOneGame() {
        for (id in listOf("1", "18446744073709551615")) {
            val action = requireNotNull(SteamClientAction.controllerConfig("620", "steam://controllerconfig/620/$id"))
            val parsed = SteamClientAction.parse(action.extra) as SteamClientAction.ControllerConfig
            assertEquals(id, parsed.layoutId)
            assertEquals("620", parsed.appId)
            assertEquals(action.extra, SteamClientAction.controllerConfig("620", id)?.extra)
        }
        for (invalid in listOf("", "0", "01", "2/3", "+1", "3 -dev", "18446744073709551616",
            "steam://controllerconfig/621/1", "steam://open/console")) {
            assertNull(SteamClientAction.controllerConfig("620", invalid))
            assertThrows(IllegalArgumentException::class.java) { SteamClientAction.parse("controllerconfig/620/$invalid") }
        }
    }

    @Test fun onlyCanonicalGameIdsReachTheLauncher() {
        listOf("620", "4294967295", "1").forEach { id ->
            val install = requireNotNull(SteamClientAction.fromInput(" $id "))
            val decoded = SteamClientAction.parse(install.extra) as SteamClientAction.Install
            assertEquals(id, decoded.appId)
        }
        assertSame(SteamClientAction.Downloads, SteamClientAction.parse("downloads"))
        assertNull(SteamClientAction.parse(null))
        assertEquals("620", SteamClientAction.fromInput("https://store.steampowered.com/app/620/Portal_2/?l=zh")?.appId)
        for (value in listOf("0", "00", "001", "4294967296", "+1", "-2", "1 -exe", "2;rm", "10\n3",
            "steam://install/12", "https://fake.com/app/1", "https://store.steampowered.com.evil/app/2",
            "https://store.steampowered.com/app/12evil", "https://store.steampowered.com/sub/123")) {
            assertNull(value, SteamClientAction.fromInput(value))
            assertThrows(IllegalArgumentException::class.java) { SteamClientAction.parse("install/$value") }
        }
    }
}
