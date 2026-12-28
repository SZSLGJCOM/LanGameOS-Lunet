package com.langame.lunet

import android.content.Context
import org.json.JSONObject
import java.io.File
import java.io.FileNotFoundException

/**
 * The debug desktop has its own store. Installing or launching in the games store would
 * reconcile unrelated payloads and leases. Never merge an APK entry into a signed catalog.
 * Both processes resolve this from the same immutable APK, even before Steam setup.
 */
internal class OfflineDesktop private constructor(val setup: JSONObject, val directory: File) {
    companion object {
        fun directory(context: Context) = File(context.filesDir, "desktop-components")

        fun resolve(context: Context, current: () -> JSONObject): OfflineDesktop? {
            if (!DevComponentConfig.adbAutomation || ComponentManager.abi(context) != "arm64-v8a") return null
            val raw = try {
                context.assets.open(DefaultSetupSource.ASSET_PATH).use(SetupConfigInput::read)
            } catch (_: FileNotFoundException) {
                return null
            }
            val setup = JSONObject(raw)
            if (!OfflineComponent.isBundled(setup.opt("sources") as? String) ||
                !hasDesktop(setup.getString("catalog"))) return null
            check(!setup.isNull("signature")) { ComponentSetupText.defaultSetupUnsigned }

            // Respect an explicitly configured desktop, as well as its installed tree.
            val base = current()
            val catalog = base.opt("catalog") as? String
            if (catalog != null && hasDesktop(catalog) &&
                !(catalog == setup.getString("catalog") && OfflineComponent.isBundled(base.opt("sources") as? String))) {
                return null
            }
            val state = File(ComponentManager.root(context), "state.json")
            if (state.isFile) {
                val items = JSONObject(state.readText()).getJSONObject("installed")
                if (items.keys().asSequence().any { items.getJSONObject(it).getString("slot") == "rootfsDesktop" }) return null
            }
            return OfflineDesktop(setup, directory(context))
        }

        private fun hasDesktop(catalog: String): Boolean {
            val items = JSONObject(catalog).getJSONArray("components")
            return (0 until items.length()).any { items.getJSONObject(it).getString("slot") == "rootfsDesktop" }
        }
    }
}
