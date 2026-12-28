package com.langame.lunet

import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.util.Log
import org.json.JSONArray
import org.json.JSONObject
import java.security.MessageDigest

/** Private local observations, never uploaded. An OS/app update invalidates their
 * preference keys; no vendor/model blacklist is bundled with the application. */
internal class DecoderExperienceStore(context: Context) {
    private val preferences = context.getSharedPreferences("decoder-experience", Context.MODE_PRIVATE)
    private val mediaModules = try {
        listOf("com.android.media", "com.android.media.swcodec").joinToString("|") { name ->
            context.packageManager.getPackageInfo(name, PackageManager.MATCH_APEX).let {
                "$name:${it.longVersionCode}:${it.lastUpdateTime}"
            }
        }
    } catch (_: PackageManager.NameNotFoundException) {
        // Mainline codecs may update independently of the OS fingerprint. If
        // module versions are not visible, observations remain local evidence
        // but cannot bias a later session under an unverified runtime identity.
        Log.i("LunetDecoder", "Media module version unavailable; decoder preferences remain session-scoped")
        "unverified-session:${java.util.UUID.randomUUID()}"
    }
    private val runtime = context.packageManager.getPackageInfo(context.packageName, 0).let {
        listOf(Build.FINGERPRINT, Build.VERSION.INCREMENTAL, Build.VERSION.SECURITY_PATCH,
            Build.HARDWARE, mediaModules, it.longVersionCode, it.lastUpdateTime).joinToString("|")
    }
    private val history = DecoderExperienceHistory(read())
    private val transientRecorded = mutableSetOf<String>()

    fun key(candidate: DecoderCandidate, target: VideoTarget): String = digest(identity(candidate, target))

    /** Rung records share the bounded history but never feed the candidate's own penalty. */
    private fun key(candidate: DecoderCandidate, target: VideoTarget, rung: LowLatencyRung): String =
        digest(identity(candidate, target) + listOf("low-latency", rung.name))

    private fun identity(candidate: DecoderCandidate, target: VideoTarget): List<Any> =
        listOf(runtime, candidate.canonicalName, candidate.kind.name, candidate.lowLatency, target.decoderIdentity())

    fun penalty(candidate: DecoderCandidate, target: VideoTarget): Int =
        history.penalty(key(candidate, target), System.currentTimeMillis())

    fun lowLatencyRung(candidate: DecoderCandidate, target: VideoTarget): LowLatencyRung {
        val now = System.currentTimeMillis()
        return candidate.startingLowLatencyRung { history.rejected(key(candidate, target, it), now) }
    }

    fun lowLatencyRungFailed(candidate: DecoderCandidate, target: VideoTarget, rung: LowLatencyRung,
        kind: DecoderFailureClass, diagnostic: String) {
        observe(DecoderExperience(key(candidate, target, rung), System.currentTimeMillis(), kind, diagnostic))
        val message = "low-latency rung=${rung.name} rejected codec=${candidate.canonicalName} target=${target.decoderIdentity()} class=$kind diagnostic=${diagnostic.take(160)}"
        Log.w("LunetDecoder", message)
        LunetDiagnostics.event("lunet.decoder", message)
    }

    fun lowLatencyRungConfirmed(candidate: DecoderCandidate, target: VideoTarget, rung: LowLatencyRung) {
        observe(DecoderExperience(key(candidate, target, rung), System.currentTimeMillis(), null,
            "decoded output at low-latency rung ${rung.name}; not a latency measurement"))
        LunetDiagnostics.event("lunet.decoder", "low-latency rung=${rung.name} confirmed codec=${candidate.canonicalName} target=${target.decoderIdentity()}")
    }

    fun failure(candidate: DecoderCandidate, target: VideoTarget, kind: DecoderFailureClass, diagnostic: String) {
        val key = key(candidate, target)
        if (kind == DecoderFailureClass.TRANSIENT && !transientRecorded.add(key)) return
        observe(DecoderExperience(key, System.currentTimeMillis(), kind, diagnostic))
        Log.w("LunetDecoder", "recovery codec=${candidate.canonicalName} target=${target.decoderIdentity()} class=$kind diagnostic=${diagnostic.take(160)}")
        LunetDiagnostics.event("lunet.decoder", "recovery codec=${candidate.canonicalName} target=${target.decoderIdentity()} class=$kind diagnostic=${diagnostic.take(160)}")
    }

    fun sustainedOutput(candidate: DecoderCandidate, target: VideoTarget) {
        observe(DecoderExperience(key(candidate, target), System.currentTimeMillis(), null,
            "decoded output progressed for 30 seconds; not a throughput qualification"))
    }

    private fun observe(record: DecoderExperience) {
        history.observe(record)
        val values = JSONArray()
        for (item in history.snapshot()) values.put(JSONObject().put("key", item.key)
            .put("at", item.recordedAtMillis).put("failure", item.failure?.name ?: "")
            .put("diagnostic", item.diagnostic).put("observations", item.observations))
        preferences.edit().putString("observations", values.toString()).apply()
    }

    private fun read(): List<DecoderExperience> {
        val raw = preferences.getString("observations", null) ?: return emptyList()
        if (raw.length > 65_536) { Log.w("LunetDecoder", "Ignoring oversized local decoder observations"); return emptyList() }
        return try {
            val values = JSONArray(raw)
            buildList {
                for (index in maxOf(0, values.length() - DecoderExperienceHistory.MAX_RECORDS) until values.length()) {
                    val item = values.getJSONObject(index)
                    val key = item.getString("key")
                    require(key.length == 64 && key.all { it in "0123456789abcdef" })
                    val kind = item.getString("failure").takeIf(String::isNotEmpty)?.let(DecoderFailureClass::valueOf)
                    add(DecoderExperience(key, item.getLong("at"), kind, item.optString("diagnostic").take(160),
                        item.optInt("observations", 1).coerceIn(1, 1_000_000)))
                }
            }
        } catch (failure: Exception) {
            Log.w("LunetDecoder", "Ignoring invalid local decoder observations", failure)
            emptyList()
        }
    }

    private fun digest(parts: List<Any>): String = MessageDigest.getInstance("SHA-256")
        .digest(parts.joinToString("\u0000").toByteArray(Charsets.UTF_8)).joinToString("") { "%02x".format(it) }
}

internal fun VideoTarget.decoderIdentity(): String =
    "$mime|$width|$height|$numerator/$denominator|$mediaProfile"
