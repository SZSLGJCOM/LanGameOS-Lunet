package com.langame.lunet

import org.json.JSONObject

/** Management requests never carry a launch AppID, game settings or a caller-provided URI. */
internal sealed class SteamClientAction(val extra: String) {
    object Downloads : SteamClientAction("downloads")
    class Install(val appId: String) : SteamClientAction("install/$appId") {
        init { require(validAppId(appId)) }
    }

    class ControllerConfig(val appId: String, val layoutId: String) :
        SteamClientAction("controllerconfig/$appId/$layoutId") {
        init { require(validAppId(appId) && validLayoutId(layoutId)) }
    }

    fun json(): JSONObject = when (this) {
        is ControllerConfig -> JSONObject().put("kind", "controllerConfig")
            .put("appId", appId).put("layoutId", layoutId)
        Downloads -> JSONObject().put("kind", "downloads")
        is Install -> JSONObject().put("kind", "install").put("appId", appId)
    }

    companion object {
        fun validAppId(id: String) = id.length in 1..10 && id[0] != '0' &&
            id.all { it in '0'..'9' } && id.toUIntOrNull() != null

        private fun validLayoutId(id: String) = id.length in 1..20 && id[0] != '0' &&
            id.all { it in '0'..'9' } && id.toULongOrNull() != null

        fun controllerConfig(appId: String, text: String): ControllerConfig? {
            val layout = text.trim().removePrefix("steam://controllerconfig/$appId/")
            return if (validAppId(appId) && validLayoutId(layout)) ControllerConfig(appId, layout) else null
        }

        fun parse(extra: String?): SteamClientAction? = when {
            extra == null -> null
            extra == Downloads.extra -> Downloads
            extra.startsWith("controllerconfig/") -> {
                val ids = extra.removePrefix("controllerconfig/")
                ControllerConfig(ids.substringBefore('/'), ids.substringAfter('/', ""))
            }
            extra.startsWith("install/") -> Install(extra.removePrefix("install/"))
            else -> throw IllegalArgumentException(uiText(R.string.steam_invalid_action))
        }

        private val storePage = Regex("""https://store\.steampowered\.com/app/([0-9]+)(?:[/#?].*)?""")

        /** Only the numeric AppID survives past the form. */
        fun fromInput(text: String): Install? {
            val value = text.trim()
            val id = storePage.matchEntire(value)?.groupValues?.get(1) ?: value
            return if (validAppId(id)) Install(id) else null
        }
    }
}
