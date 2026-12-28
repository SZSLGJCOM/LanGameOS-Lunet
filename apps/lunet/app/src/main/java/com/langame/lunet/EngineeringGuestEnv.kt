package com.langame.lunet

/**
 * One-shot LUNET_* environment for the next guest session. Staging is
 * in-process memory only; nothing is written to disk or the rootfs.
 * [takeMemory] is consumed by [PlaySessionNative.linuxGuestSpec] into the
 * launch JSON and applied once at guest spawn.
 *
 * [KEY_STEAM_USER_ARGS], [KEY_DEBUG_WAYLAND_DEBUG] and [KEY_DEBUG_EGL_LOG_LEVEL]
 * also have value whitelists; keep them in step with
 * crates/lunet-pc-runtime/src/engineering_guest_env.rs and guest/lunet-steam.
 */
internal object EngineeringGuestEnv {
    const val CASE_GUEST_ENV = "guest-env"
    const val EXTRA_GUEST_ENV = "guest_env"
    const val SPEC_FIELD = "engineeringGuestEnv"
    const val MENU_REQUEST = "LUNET_OPENTTD_MENU"

    const val KEY_PREFIX = "LUNET_"
    private const val MAX_KEY = 64
    private const val MAX_VALUE = 256
    private const val MAX_PAIRS = 16

    const val KEY_STEAM_USER_ARGS = "LUNET_STEAM_USER_ARGS"
    const val KEY_DEBUG_WAYLAND_DEBUG = "LUNET_DEBUG_WAYLAND_DEBUG"
    const val KEY_DEBUG_EGL_LOG_LEVEL = "LUNET_DEBUG_EGL_LOG_LEVEL"
    private val WAYLAND_DEBUG_VALUES = setOf("1", "client", "server")
    private val EGL_LOG_LEVEL_VALUES = setOf("debug", "info", "warning", "fatal")
    private val WEBHELPER_DEBUG_FLAGS = setOf(
        "--in-process-gpu",
        "--enable-logging",
        "--enable-logging=stderr",
        "--enable-gpu-service-logging",
    )
    private val VMODULE_ENTRY = Regex("[A-Za-z0-9_*./-]+=[0-9]")

    /**
     * Keys an engineering launch intent may stage directly. An activity start is
     * delivered even when the app process is cached, unlike the fixture broadcast.
     */
    val LAUNCH_KEYS = listOf(KEY_STEAM_USER_ARGS, KEY_DEBUG_WAYLAND_DEBUG, KEY_DEBUG_EGL_LOG_LEVEL)

    /** Whitespace separates; commas too, except inside `--vmodule=`. */
    fun splitSteamUserArgs(value: String): List<String> =
        value.split(Regex("\\s+")).filter { it.isNotEmpty() }.flatMap { word ->
            if (word.startsWith("--vmodule=")) listOf(word)
            else word.split(',').filter { it.isNotEmpty() }
        }

    fun isWebhelperDebugFlag(tok: String): Boolean {
        if (tok in WEBHELPER_DEBUG_FLAGS) return true
        if (tok.startsWith("--v=")) {
            val level = tok.removePrefix("--v=")
            return level.length == 1 && level[0] in '0'..'9'
        }
        if (tok.startsWith("--vmodule=")) {
            val list = tok.removePrefix("--vmodule=")
            return list.isNotEmpty() && list.split(',').all { VMODULE_ENTRY.matches(it) }
        }
        return false
    }

    private fun flagName(tok: String): String =
        tok.substringBefore('=').filter { it.isLetterOrDigit() && it.code < 128 || it == '-' || it == '_' }.take(40)

    /** Null when the value is allowed, else the rejection reason. */
    fun valueRejection(key: String, value: String): String? = when (key) {
        KEY_STEAM_USER_ARGS -> {
            val tokens = splitSteamUserArgs(value)
            if (tokens.isEmpty()) "value"
            else tokens.firstOrNull { !isWebhelperDebugFlag(it) }?.let { "arg:${flagName(it)}" }
        }
        KEY_DEBUG_WAYLAND_DEBUG -> if (value in WAYLAND_DEBUG_VALUES) null else "value"
        KEY_DEBUG_EGL_LOG_LEVEL -> if (value in EGL_LOG_LEVEL_VALUES) null else "value"
        else -> null
    }

    /** Intent / broadcast keys that are not environment variables. */
    private val CONTROL_KEYS = setOf("token", "case", EXTRA_GUEST_ENV, "width", "height")

    data class StageResult(
        val accepted: List<Pair<String, String>>,
        val rejected: List<Pair<String, String>>,
    ) {
        fun encode(): String = encodePairs(accepted)
        fun describe(): String {
            val acceptedKeys = accepted.joinToString(",") { it.first }
            val rejectedKeys = rejected.joinToString(",") { "${it.first}(${it.second})" }
            return "engineering-guest-env accepted=${accepted.size} rejected=${rejected.size} accepted_keys=[$acceptedKeys] rejected_keys=[$rejectedKeys]"
        }
    }

    private val lock = Any()
    private var memory: List<Pair<String, String>> = emptyList()

    fun isValidKey(key: String): Boolean {
        if (!key.startsWith(KEY_PREFIX) || key.length <= KEY_PREFIX.length || key.length > MAX_KEY) {
            return false
        }
        return key.all { it.isDigit() || it == '_' || it in 'A'..'Z' }
    }

    fun isValidValue(value: String): Boolean =
        value.isNotEmpty() &&
            value.length <= MAX_VALUE &&
            '\u0000' !in value &&
            '\n' !in value &&
            '\r' !in value

    fun classify(pairs: Iterable<Pair<String, String>>): StageResult {
        val accepted = ArrayList<Pair<String, String>>()
        val rejected = ArrayList<Pair<String, String>>()
        for ((rawKey, rawValue) in pairs) {
            val key = rawKey.trim()
            val value = rawValue.trim()
            if (key.isEmpty()) continue
            when {
                isValidKey(key) && isValidValue(value) -> {
                    val why = valueRejection(key, value)
                    if (why != null) {
                        rejected += key to why
                    } else if (accepted.size >= MAX_PAIRS) {
                        rejected += key to "too_many"
                    } else {
                        val idx = accepted.indexOfFirst { it.first == key }
                        if (idx >= 0) accepted[idx] = key to value else accepted += key to value
                    }
                }
                !key.startsWith(KEY_PREFIX) -> rejected += key to "prefix"
                !isValidKey(key) -> rejected += key to "key"
                else -> rejected += key to "value"
            }
        }
        return StageResult(accepted, rejected)
    }

    fun parsePayload(payload: String): StageResult {
        val pairs = payload.split('\n').mapNotNull { raw ->
            val line = raw.trim().trimEnd('\r')
            if (line.isEmpty()) null
            else {
                val eq = line.indexOf('=')
                if (eq < 0) line to "" else line.substring(0, eq) to line.substring(eq + 1)
            }
        }
        return classify(pairs)
    }

    /**
     * Collect env candidates from broadcast extras. Control keys are ignored
     * (not rejected). [payload] is the optional `guest_env` body.
     */
    fun collect(entries: Iterable<Pair<String, String>>, payload: String?): StageResult {
        val pairs = ArrayList<Pair<String, String>>()
        if (!payload.isNullOrBlank()) {
            payload.split('\n').map { it.trim().trimEnd('\r') }.filter { it.isNotEmpty() }.forEach { line ->
                val eq = line.indexOf('=')
                if (eq < 0) pairs += line to "" else pairs += line.substring(0, eq) to line.substring(eq + 1)
            }
        }
        for ((key, value) in entries) {
            if (key in CONTROL_KEYS) continue
            pairs += key to value
        }
        return classify(pairs)
    }

    fun encodePairs(pairs: List<Pair<String, String>>): String =
        pairs.joinToString(separator = "") { "${it.first}=${it.second}\n" }

    fun stageMemory(pairs: List<Pair<String, String>>) {
        synchronized(lock) {
            memory = pairs.toList()
        }
    }

    /** Add [pairs] to the bag (same key replaces) instead of replacing the bag. */
    fun mergeMemory(pairs: List<Pair<String, String>>) {
        synchronized(lock) {
            val merged = memory.toMutableList()
            for (pair in pairs) {
                val idx = merged.indexOfFirst { it.first == pair.first }
                if (idx >= 0) merged[idx] = pair else merged += pair
            }
            memory = merged
        }
    }

    /** Classify the [LAUNCH_KEYS] string extras of an engineering launch intent. */
    fun collectLaunchExtras(get: (String) -> String?): StageResult =
        classify(LAUNCH_KEYS.mapNotNull { key -> get(key)?.let { key to it } })

    fun takeMemory(): List<Pair<String, String>> {
        synchronized(lock) {
            val taken = memory
            memory = emptyList()
            return taken
        }
    }

    fun resetForTests() {
        synchronized(lock) { memory = emptyList() }
    }

    /** Consume the bag as a KEY=VALUE payload, or null when empty. */
    fun takeEncoded(menuOnly: Boolean = false): String? {
        val pending = takeMemory()
        // A token-verified menu request owns this launch completely. An earlier
        // fixture may have staged a different binary directory or a new game.
        if (menuOnly) return encodePairs(listOf(
            MENU_REQUEST to "1", "LUNET_GUEST_RUNTIME" to "proot",
            "LUNET_OFFICIAL_OPENTTD" to "0", "LUNET_X11_SHM_ANIM" to "0",
        ))
        return if (pending.isEmpty()) null else encodePairs(pending)
    }

    /** Consume the bag and attach it to a linuxGuest launch spec. */
    fun applyToSpec(spec: org.json.JSONObject, menuOnly: Boolean = false) {
        takeEncoded(menuOnly)?.let { spec.put(SPEC_FIELD, it) }
    }
}
