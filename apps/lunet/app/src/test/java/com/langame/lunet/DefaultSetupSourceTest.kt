package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.net.UnknownHostException

class DefaultSetupSourceTest {
    @Test
    fun assetAndProductPathsAreLocalAndHaveNoRemoteUrl() {
        assertEquals("lunet-setup/default-setup.json", DefaultSetupSource.ASSET_PATH)
        assertEquals("lunet-product/default-setup.json", DefaultSetupSource.TRUSTED_PRODUCT_RELATIVE)
        assertFalse(DefaultSetupSource.ASSET_PATH.contains("://"))
        assertFalse(DefaultSetupSource.TRUSTED_PRODUCT_RELATIVE.contains("://"))
    }

    @Test
    fun previewRejectsGamehubHostsAndKeepsLangameHosts() {
        assertEquals("gamehub.xiaoji.com", DefaultSetupSource.hostOf("https://gamehub.xiaoji.com/catalog.json"))
        assertEquals(
            listOf("https://gamehub.xiaoji.com/catalog.json", "clientgsw.vgabc.com"),
            DefaultSetupSource.disallowedPreviewHosts(
                listOf(
                    "https://gamehub.xiaoji.com/catalog.json",
                    "catalog.langame.example",
                    "clientgsw.vgabc.com",
                ),
            ),
        )
        assertEquals(
            emptyList<String>(),
            DefaultSetupSource.disallowedPreviewHosts(listOf("catalog.langame.example")),
        )
    }

    @get:Rule val folder = TemporaryFolder()

    private val remote = DefaultCatalogPolicy.RemoteCatalogSource(
        "https://drivers.lunet.example/v1/setup.json", setOf(".lunet.example"),
    )

    @Test
    fun missingOrRejectedSourcesStopBeforeReadingAnyBytes() {
        val cases = listOf(
            null to ComponentSetupText.noDefaultSetup,
            remote.copy(requireSignature = false) to ComponentSetupText.defaultSetupUnsigned,
            remote.copy(url = "http://drivers.lunet.example/setup.json") to ComponentSetupText.defaultSetupRejected,
            remote.copy(url = "https://gamehub.xiaoji.com/setup.json", trustedHosts = setOf("gamehub.xiaoji.com")) to
                ComponentSetupText.defaultSetupRejected,
            remote.copy(url = "https://other-host.example/setup.json") to ComponentSetupText.defaultSetupRejected,
        )
        for ((source, message) in cases) {
            val failure = assertThrows(IllegalStateException::class.java) {
                DefaultSetupSource.prepare<Unit>(false, false, source,
                    loadLocalBytes = { error("Unexpected local read") },
                    fetchRemoteBytes = { error("Unexpected fetch: $it") },
                ) { error("Unexpected preview") }
            }
            assertEquals(message, failure.message)
            val action = if (message == ComponentSetupText.defaultSetupRejected) "请更新 Lunet 或导入可信的安装配置"
                else "请选择已核验的安装配置文件"
            assertTrue(message.contains(action))
            assertFalse(message.contains("://"))
        }
    }

    @Test
    fun onlyReviewedLocalBytesCanProceedToImport() {
        val catalog = folder.root.resolve("catalog.json")
        val original = "previous selection"
        catalog.writeText(original)
        val bytes = """{"ok":true}"""
        fun review(bundled: Boolean, checks: DefaultSetupSource.PreviewChecks) = DefaultSetupSource.prepare(
            bundled, !bundled, remote, { bytes }, { error("Unexpected network request") },
        ) { input -> input.length to checks }
        for ((bundled, checks, reason) in listOf(
            Triple(true, DefaultSetupSource.PreviewChecks(false), ComponentSetupText.defaultSetupUnsigned),
            Triple(false, DefaultSetupSource.PreviewChecks(true, listOf("https://gamehub.xiaoji.com/catalog.json")),
                ComponentSetupText.defaultSetupRejected),
        )) {
            val failure = assertThrows(IllegalStateException::class.java) {
                catalog.writeText(review(bundled, checks).first)
            }
            assertEquals(reason, failure.message)
            assertEquals(original, catalog.readText())
        }
        assertEquals(bytes to bytes.length, review(true, DefaultSetupSource.PreviewChecks(signatureVerified = true)))
    }

    @Test
    fun trustedDescriptorReturnsTheExactReviewedBundleAndSummary() {
        val descriptor = folder.newFile(DefaultSetupSource.REMOTE_CATALOG_FILE_NAME)
        descriptor.writeText("""{"url":"${remote.url}","trustedHosts":[".lunet.example"]}""")
        val parsed = DefaultSetupSource.loadRemoteCatalogConfig(descriptor)
        assertEquals(remote, parsed)
        val fetchedUrls = mutableListOf<String>()
        val bytes = """{"schema":1,"driver":"turnip-next"}"""
        val reviewed = DefaultSetupSource.prepare(
            false, false, parsed,
            loadLocalBytes = { error("Unexpected local read") },
            fetchRemoteBytes = { url -> fetchedUrls.add(url); bytes },
        ) { input ->
            input.length to DefaultSetupSource.PreviewChecks(true, listOf("https://drivers.lunet.example/blobs"))
        }
        assertEquals(listOf(remote.url), fetchedUrls)
        assertEquals(bytes to bytes.length, reviewed)
    }

    @Test
    fun failedRemoteReviewDoesNotReplaceTheCatalog() {
        val catalog = folder.root.resolve("catalog.json")
        val signed = DefaultSetupSource.PreviewChecks(true, listOf("drivers.lunet.example"))
        for ((checks, reason) in listOf(
            signed.copy(signatureVerified = false) to ComponentSetupText.defaultSetupUnsigned,
            signed.copy(hosts = listOf("https://gamehub.xiaoji.com/blob.tar.zst")) to ComponentSetupText.defaultSetupRejected,
        )) {
            val failure = assertThrows(IllegalStateException::class.java) {
                val reviewed = DefaultSetupSource.prepare(false, false, remote,
                    { error("Unexpected local read") }, { "{}" }) { Unit to checks }
                catalog.writeText(reviewed.first)
            }
            assertEquals(reason, failure.message)
            assertFalse(catalog.exists())
        }
        val offline = assertThrows(UnknownHostException::class.java) {
            val reviewed = DefaultSetupSource.prepare(false, false, remote,
                { error("Unexpected local read") }, { throw UnknownHostException("offline") }) { Unit to signed }
            catalog.writeText(reviewed.first)
        }
        assertTrue(ComponentSetupText.reason(offline).contains("网络连接失败"))
        assertFalse(catalog.exists())
    }
}
