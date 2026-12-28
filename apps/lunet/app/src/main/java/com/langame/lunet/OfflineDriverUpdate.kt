package com.langame.lunet

import android.content.Context
import android.util.Log
import org.json.JSONObject
import java.io.File
import java.io.FileNotFoundException

/**
 * Debug lab only. Leave the private setup/catalog, sources, detached signatures and
 * title pins untouched. Only installed children of an exact predecessor are visible
 * in a legacy unsigned catalog. Their bytes always come from the signed APK kit.
 */
internal object OfflineDriverUpdate {
    private const val SLOT = "vulkanDriver"
    private const val TAG = "LunetDriver"
    private const val REQUEST = "driver-readback.json"

    private fun JSONObject.items(): List<JSONObject> {
        val items = getJSONArray("components")
        return List(items.length()) { items.getJSONObject(it) }
    }

    private fun kit(context: Context): String? = try {
        context.assets.open(DefaultSetupSource.ASSET_PATH).use(SetupConfigInput::read)
    } catch (_: FileNotFoundException) {
        null
    }

    private fun eligible(base: JSONObject) = base.has("catalog") && base.isNull("signature") &&
        !OfflineComponent.isBundled(base.opt("sources") as? String)

    private fun candidates(base: JSONObject, bundle: JSONObject): List<JSONObject> {
        if (!eligible(base) || !OfflineComponent.isBundled(bundle.opt("sources") as? String)) return emptyList()
        val original = JSONObject(base.getString("catalog")).items()
        val signed = JSONObject(bundle.getString("catalog")).items()
        return signed.filter { next ->
            val hash = next.getString("sha256")
            val id = next.getString("id")
            val previous = id.removeSuffix("-wsi-" + hash.take(8))
            if (previous == id || next.getString("slot") != SLOT || next.getString("abi") != "aarch64-glibc" ||
                next.optJSONObject("driverCompat")?.optString("driverKind") != "guest-glibc" ||
                next.optString("entry") != "icd.json" || original.any { it.getString("id") == id }) return@filter false
            val old = signed.singleOrNull { it.getString("id") == previous && it.getString("slot") == SLOT }
                ?: return@filter false
            original.singleOrNull { it.getString("id") == previous && it.getString("slot") == SLOT }
                ?.getString("sha256") == old.getString("sha256")
        }
    }

    /** Rebuild the view from immutable assets and native state. No second mutable catalog. */
    fun extend(context: Context, base: JSONObject): JSONObject {
        if (!DevComponentConfig.adbAutomation || !eligible(base)) return base
        val state = File(ComponentManager.root(context), "state.json")
        if (!state.isFile) return base
        val installed = JSONObject(state.readText()).getJSONObject("installed")
        if (!installed.keys().asSequence().any { it.contains("-wsi-") }) return base
        val bundle = kit(context)?.let(::JSONObject) ?: return base
        val added = candidates(base, bundle).filter { candidate ->
            val item = installed.optJSONObject(candidate.getString("id"))
            item?.optString("slot") == SLOT && item.optString("sha256") == candidate.getString("sha256")
        }
        if (added.isEmpty()) return base
        val catalog = JSONObject(base.getString("catalog"))
        for (item in added) catalog.getJSONArray("components").put(item)
        return base.put("catalog", catalog.toString())
    }

    /** Never redirect an online request or use an offline key for a user-provided catalog. */
    fun source(context: Context, base: JSONObject, id: String): JSONObject? {
        if (!DevComponentConfig.adbAutomation || !id.contains("-wsi-") || !eligible(base)) return null
        val bundle = kit(context)?.let(::JSONObject) ?: return null
        return bundle.takeIf { candidates(base, it).any { item -> item.getString("id") == id } }
    }

    /** There is no exported intent to switch drivers. run-as writes the one-shot
     * readback under the debug app UID after a physical-device render test. */
    fun consume(context: Context) {
        if (!DevComponentConfig.adbAutomation) return
        val file = File(ComponentManager.root(context), REQUEST)
        if (!file.isFile) return
        ComponentManager.submit({
            RuntimeDataLease.acquire(context.filesDir).use {
                check(file.length() in 1..2048)
                val proof = JSONObject(file.readText())
                check(file.delete()) // Never retry a stale operator request on startup.
                val sha = proof.getString("sha256")
                check(sha.matches(Regex("[a-f0-9]{64}")))
                val old = proof.getString("previous")
                val id = old + "-wsi-" + sha.take(8)
                val raw = kit(context) ?: error(uiText(R.string.setup_offline_missing_driver))
                val bundle = JSONObject(raw)
                check(ComponentManager.previewSetup(context, raw).getBoolean("offline"))
                val status = ComponentManager.status(context)
                check(status.getString("tier") == proof.getString("tier"))
                val slots = status.getJSONArray("slots")
                val slot = List(slots.length()) { slots.getJSONObject(it) }.single { it.getString("slot") == SLOT }
                val active = slot.getString("active")
                check(!slot.getBoolean("fallback") && (active == old || active == id))
                val state = JSONObject(File(file.parentFile, "state.json").readText())
                val held = state.optJSONObject("held")
                check(held?.has(old) != true && held?.has(id) != true)
                val entry = JSONObject(bundle.getString("catalog")).items().single { it.getString("id") == id }
                check(entry.getString("sha256") == sha && entry.getString("slot") == SLOT)
                val tiers = entry.getJSONArray("gpuTiers")
                check((0 until tiers.length()).any { tiers.getString(it) == proof.getString("tier") })
                val installed = state.getJSONObject("installed").optJSONObject(id)
                if (installed != null) check(installed.getString("sha256") == sha && installed.getString("slot") == SLOT)
                if (active == old) {
                    ComponentManager.stageAndPromote(context, id, proof, bundle, installed == null)
                }
                val after = ComponentManager.status(context).getJSONArray("slots")
                check((0 until after.length()).any { after.getJSONObject(it).optString("active") == id })
                id
            }
        }) { result ->
            result.onSuccess { Log.i(TAG, "selected $it") }
                .onFailure { Log.w(TAG, "upgrade stopped: " + it.javaClass.simpleName) }
        }
    }
}
