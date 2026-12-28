package com.langame.lunet

import java.io.File

/**
 * Host-side process-isolation acceptance for the local Linux runtime.
 * The source manifest must declare that the local session runs in a process
 * other than the application process. A runtime failure, or a session that
 * still shares the app process, must not be recorded as a local pass.
 * This does not start a session or change [LinuxSessionActivity].
 */
internal object LocalRuntimeProcess {
    const val APPLICATION_ID = "com.langame.lunet"
    const val SESSION_ACTIVITY = ".LinuxSessionActivity"
    const val SESSION_SERVICE = ".LinuxSessionService"
    const val MAIN_ACTIVITY = ".MainActivity"

    data class Identity(
        val processName: String,
        val pid: Int = 0,
    )

    data class ManifestInspection(
        val applicationProcess: String? = null,
        val declaredProcessByComponent: Map<String, String?>,
    ) {
        fun sessionProcesses(): Map<String, String?> =
            declaredProcessByComponent.filterKeys {
                it == SESSION_ACTIVITY || it == SESSION_SERVICE
            }

        fun isSeparated(applicationId: String = APPLICATION_ID): Boolean {
            val sessions = sessionProcesses()
            return sessions.keys.containsAll(setOf(SESSION_ACTIVITY, SESSION_SERVICE)) &&
                sessions.values.all { isDeclaredProcessSeparated(applicationId, it, applicationProcess) }
        }

        fun mainActivityStaysInApplicationProcess(applicationId: String = APPLICATION_ID): Boolean {
            if (!declaredProcessByComponent.containsKey(MAIN_ACTIVITY)) return false
            val relocatedApp = !applicationProcess.isNullOrBlank() &&
                resolveProcess(applicationId, applicationProcess) != applicationId
            if (relocatedApp) return false
            return resolveProcess(applicationId, declaredProcessByComponent[MAIN_ACTIVITY]) == applicationId
        }
    }

    fun isSeparated(app: Identity, runtime: Identity): Boolean {
        val appName = app.processName.trim()
        val runtimeName = runtime.processName.trim()
        if (appName.isEmpty() || runtimeName.isEmpty()) return false
        if (runtimeName == appName) return false
        if (app.pid != 0 && runtime.pid != 0 && app.pid == runtime.pid) return false
        return true
    }

    fun resolveProcess(applicationId: String, declaredProcess: String?): String {
        val process = declaredProcess?.trim().orEmpty()
        if (process.isEmpty()) return applicationId
        return if (process.startsWith(":")) applicationId + process else process
    }

    fun isDeclaredProcessSeparated(
        applicationId: String,
        declaredProcess: String?,
        applicationProcess: String? = null,
    ): Boolean {
        val process = declaredProcess?.trim().orEmpty()
        if (process.isEmpty() || applicationId.isBlank()) return false
        return isSeparated(
            Identity(resolveProcess(applicationId, applicationProcess)),
            Identity(resolveProcess(applicationId, process)),
        )
    }

    /**
     * A local first-present only counts as a pass when the runtime is in a different
     * process and did not fail. Sharing the app process is treated as not a local pass.
     */
    fun recordLocalOutcome(
        previous: LocalPlayability.Acceptance,
        app: Identity,
        runtime: Identity,
        firstPresent: Boolean,
        failed: Boolean = false,
    ): LocalPlayability.Acceptance {
        val localOk = isSeparated(app, runtime) && firstPresent && !failed
        return LocalPlayability.record(
            previous,
            LocalPlayability.Outcome(
                LocalPlayability.Path.Local,
                firstPresent = localOk,
                completed = localOk,
            ),
        )
    }

    fun inspectManifest(
        xml: String,
        componentNames: Set<String> = setOf(SESSION_ACTIVITY, SESSION_SERVICE, MAIN_ACTIVITY),
    ): ManifestInspection {
        val declared = LinkedHashMap<String, String?>()
        val applicationTag = Regex(
            """<application\s+([^>]*?)\s*>""",
            setOf(RegexOption.IGNORE_CASE, RegexOption.DOT_MATCHES_ALL),
        )
        val componentTag = Regex(
            """<(activity|service)\s+([^>]*?)\s*/?>""",
            setOf(RegexOption.IGNORE_CASE, RegexOption.DOT_MATCHES_ALL),
        )
        val nameAttr = Regex("""android:name\s*=\s*"([^"]+)"""")
        val processAttr = Regex("""android:process\s*=\s*"([^"]+)"""")
        val applicationProcess = applicationTag.find(xml)?.let { processAttr.find(it.groupValues[1])?.groupValues?.get(1) }
        for (match in componentTag.findAll(xml)) {
            val attrs = match.groupValues[2]
            val name = nameAttr.find(attrs)?.groupValues?.get(1) ?: continue
            if (name !in componentNames) continue
            declared[name] = processAttr.find(attrs)?.groupValues?.get(1)
        }
        return ManifestInspection(applicationProcess, declared)
    }

    fun locateSourceManifest(start: File = File(System.getProperty("user.dir") ?: ".")): File {
        var dir: File? = start.absoluteFile
        repeat(8) {
            val current = dir ?: return@repeat
            for (relative in listOf(
                "src/main/AndroidManifest.xml",
                "app/src/main/AndroidManifest.xml",
                "apps/lunet/app/src/main/AndroidManifest.xml",
            )) {
                val candidate = File(current, relative)
                if (candidate.isFile) return candidate
            }
            dir = current.parentFile
        }
        error("AndroidManifest.xml not found from ${start.absolutePath}")
    }
}