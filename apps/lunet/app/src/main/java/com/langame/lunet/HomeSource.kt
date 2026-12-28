package com.langame.lunet

/** Product home content sources shown as header tabs. */
internal enum class HomeSource(val id: String) {
    Steam("steam"),
    Epic("epic"),
    Gog("gog"),
    Local("local"),
    Stream("stream");

    companion object {
        fun fromExtra(value: String?): HomeSource? =
            entries.firstOrNull { it.id.equals(value?.trim(), ignoreCase = true) }
    }
}

internal data class SteamGame(
    val appId: String,
    val title: String,
    val lastUpdatedSeconds: Long = 0,
    val lastLaunchedMillis: Long = 0,
    val localCoverPath: String? = null,
    val installed: Boolean = true,
    val steamDir: String? = null,
)
