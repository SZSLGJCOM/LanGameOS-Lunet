package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.time.ZoneId
import java.util.zip.ZipInputStream

class DiagnosticPackageTest {
    private val zone = ZoneId.of("Asia/Shanghai")
    private val first = "0f8fad5b-d9cb-469f-a165-70867728950e"
    private val second = "7c9e6679-7425-40de-944b-e07fc1f90ae7"

    private fun line(session: String, message: String) =
        "{\"timestampUnixMs\":1,\"sessionId\":\"$session\",\"sequence\":1,\"data\":{\"message\":\"$message\"}}"

    @Test
    fun fileNameUsesLocalTimeAndMatchesProviderAllowList() {
        val name = DiagnosticPackage.fileName(1_762_861_800_000, zone)
        assertEquals("lunet-diagnostics-20251111-195000.zip", name)
        assertTrue(DiagnosticPackage.FILE_NAME.matches(name))
        assertTrue(!DiagnosticPackage.FILE_NAME.matches("../lunet-diagnostics-20251111-195000.zip"))
    }

    @Test
    fun logsAreSplitIntoOneDirectoryPerSession() {
        val entries = DiagnosticPackage.entries("{\"reportId\":\"r\"}", listOf(
            "application" to listOf(line(first, "a"), line(second, "b"), "not json"),
            "startup" to listOf(line(first, "device_report")),
            "../evil" to listOf(line(second, "c")),
        ), 1_762_861_800_000, zone)
        assertEquals(listOf("README.txt", "report.json",
            "sessions/$first/application.log", "sessions/$first/startup.log",
            "sessions/$second/application.log", "sessions/$second/other.log",
            "sessions/unknown/application.log"), entries.map { it.first })
        assertEquals("{\"reportId\":\"r\"}", entries[1].second)
        assertEquals(line(first, "a") + "\n", entries[2].second)
        assertTrue(entries[0].second.contains("不会自动上传"))
    }

    @Test
    fun zipRoundTripsUtf8Entries() {
        val entries = listOf("README.txt" to "诊断包\n", "report.json" to "{}")
        val bytes = ByteArrayOutputStream().also { DiagnosticPackage.write(entries, it) }.toByteArray()
        val read = mutableListOf<Pair<String, String>>()
        ZipInputStream(ByteArrayInputStream(bytes)).use { zip ->
            while (true) {
                val entry = zip.nextEntry ?: break
                read += entry.name to zip.readBytes().toString(Charsets.UTF_8)
            }
        }
        assertEquals(entries, read)
    }

    @Test
    fun reportTextCoversCategoriesSizesAndPreviewBound() {
        assertEquals("手动生成的诊断包", DiagnosticReportText.title("device_report"))
        assertEquals("原生崩溃", DiagnosticReportText.title("native_crash"))
        assertEquals("诊断记录", DiagnosticReportText.title("something_new"))
        assertEquals("512 B", DiagnosticReportText.size(512))
        assertEquals("1.5 KB", DiagnosticReportText.size(1536))
        val report = LocalDiagnosticReport("id", 1_762_861_800_000, "hang", 2048)
        assertEquals("11月11日 19:50 · 2.0 KB", DiagnosticReportText.description(report, zone))
        val long = "x".repeat(DiagnosticReportText.PREVIEW_CHARACTERS + 10)
        val preview = DiagnosticReportText.preview(long)
        assertTrue(preview.startsWith("x".repeat(DiagnosticReportText.PREVIEW_CHARACTERS) + "\n"))
        assertTrue(preview.contains("完整内容"))
        assertEquals("short", DiagnosticReportText.preview("short"))
    }
}
