package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class LocalRuntimeProcessTest {
    private val app = LocalRuntimeProcess.Identity("com.langame.lunet", pid = 100)
    private val runtime = LocalRuntimeProcess.Identity("com.langame.lunet:runtime", pid = 200)

    @Test
    fun localRuntimeMustBeSeparatedFromTheAppProcess() {
        assertTrue(LocalRuntimeProcess.isSeparated(app, runtime))
        assertTrue(
            LocalRuntimeProcess.isDeclaredProcessSeparated("com.langame.lunet", ":runtime"),
        )
        assertFalse(LocalRuntimeProcess.isSeparated(app, LocalRuntimeProcess.Identity("", pid = 200)))
        assertFalse(
            LocalRuntimeProcess.isSeparated(
                app,
                LocalRuntimeProcess.Identity("com.langame.lunet", pid = 200),
            ),
        )
        assertFalse(
            LocalRuntimeProcess.isSeparated(
                app,
                LocalRuntimeProcess.Identity("com.langame.lunet:runtime", pid = 100),
            ),
        )
        assertFalse(LocalRuntimeProcess.isDeclaredProcessSeparated("com.langame.lunet", null))
        assertFalse(LocalRuntimeProcess.isDeclaredProcessSeparated("com.langame.lunet", ""))
        assertFalse(
            LocalRuntimeProcess.isDeclaredProcessSeparated("com.langame.lunet", "com.langame.lunet"),
        )
        assertFalse(
            LocalRuntimeProcess.isDeclaredProcessSeparated(
                "com.langame.lunet",
                ":runtime",
                applicationProcess = ":runtime",
            ),
        )
    }

    @Test
    fun runtimeFailureOrSharedProcessDoesNotCountAsLocalPassed() {
        val none = LocalPlayability.Acceptance()
        val sharedPresent = LocalRuntimeProcess.recordLocalOutcome(
            none, app, app, firstPresent = true, failed = false,
        )
        assertFalse(sharedPresent.localPassed)

        val separatedButFailed = LocalRuntimeProcess.recordLocalOutcome(
            none, app, runtime, firstPresent = false, failed = true,
        )
        assertFalse(separatedButFailed.localPassed)

        val failedAfterAPresentToken = LocalRuntimeProcess.recordLocalOutcome(
            none, app, runtime, firstPresent = true, failed = true,
        )
        assertFalse(failedAfterAPresentToken.localPassed)

        val ok = LocalRuntimeProcess.recordLocalOutcome(
            none, app, runtime, firstPresent = true, failed = false,
        )
        assertTrue(ok.localPassed)
    }

    @Test
    fun inspectManifestRequiresADeclaredSessionProcessAndKeepsMainInTheAppProcess() {
        val xml = """
            <manifest>
              <application>
                <activity android:name=".LinuxSessionActivity" android:process=":runtime" />
                <service android:name=".LinuxSessionService"
                    android:process=":runtime" />
                <activity android:name=".MainActivity" />
              </application>
            </manifest>
        """.trimIndent()
        val separated = LocalRuntimeProcess.inspectManifest(xml)
        assertTrue(separated.isSeparated("com.langame.lunet"))
        assertTrue(separated.mainActivityStaysInApplicationProcess("com.langame.lunet"))
        assertEquals(":runtime", separated.declaredProcessByComponent[".LinuxSessionActivity"])
        assertEquals(":runtime", separated.declaredProcessByComponent[".LinuxSessionService"])

        val shared = LocalRuntimeProcess.inspectManifest(
            """<service android:name=".LinuxSessionService" android:exported="false" />""",
        )
        assertFalse(shared.isSeparated("com.langame.lunet"))
        assertEquals(null, shared.declaredProcessByComponent[".LinuxSessionService"])

        val movedApp = LocalRuntimeProcess.inspectManifest(
            """
            <application android:process=":runtime">
              <activity android:name=".LinuxSessionActivity" android:process=":runtime" />
              <service android:name=".LinuxSessionService" android:process=":runtime" />
              <activity android:name=".MainActivity" android:process=":runtime" />
            </application>
            """.trimIndent(),
        )
        assertFalse(movedApp.isSeparated("com.langame.lunet"))
        assertFalse(movedApp.mainActivityStaysInApplicationProcess("com.langame.lunet"))
    }

    @Test
    fun sourceManifestMustDeclareLocalSessionInASeparateProcess() {
        val file = LocalRuntimeProcess.locateSourceManifest()
        val inspection = LocalRuntimeProcess.inspectManifest(file.readText())
        assertEquals(
            setOf(".LinuxSessionActivity", ".LinuxSessionService", ".MainActivity"),
            inspection.declaredProcessByComponent.keys,
        )
        assertTrue(
            "LinuxSessionActivity and LinuxSessionService must declare android:process " +
                "other than the application process",
            inspection.isSeparated(),
        )
        assertTrue(
            "MainActivity must stay in the application process",
            inspection.mainActivityStaysInApplicationProcess(),
        )
        assertTrue(
            inspection.sessionProcesses().values.all { !it.isNullOrBlank() },
        )
    }
}