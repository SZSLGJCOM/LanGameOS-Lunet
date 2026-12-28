package com.langame.lunet

import android.content.Context
import java.io.File
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale

/** One choice on the 「客户机语言」 sheet; [tag] is what [GuestLocaleEnv.LOCALE_ENV] carries. */
internal data class GuestLanguageOption(val tag: String, private val labelId: Int) {
    val label get() = uiText(labelId)
}

/**
 * The guest language override. Default is 「跟随系统」 (nothing stored). A chosen value
 * reaches the guest only as the language tag in [GuestLocaleEnv.LOCALE_ENV]
 * (`LUNET_GUEST_LOCALE`), where `lunet-guest-launcher` `guest_locale` turns it into `LANG` and
 * `steam_language` into Steam's language; this file has no locale mapping of its own.
 *
 * [OPTIONS] are the six locales the SteamOS rootfs recipe generates
 * (`docs/lunet-steamos-rootfs-channel-b.md` §5 step 2, the `locale.gen` lines), as the device-style
 * tags `guest_locale` maps onto them. A rootfs without that compiled locale still gets `C.UTF-8`;
 * [GuestLocaleResult] shows what a session really used.
 */
internal object GuestLanguage {
    const val PREFS = "lunet_guest_language"
    private const val KEY = "tag"

    val OPTIONS = listOf(
        GuestLanguageOption("zh-Hans-CN", R.string.home_guest_chinese),
        GuestLanguageOption("zh-Hant-TW", R.string.home_guest_tw),
        GuestLanguageOption("zh-Hant-HK", R.string.home_guest_hk),
        GuestLanguageOption("ja-JP", R.string.home_guest_japanese),
        GuestLanguageOption("ko-KR", R.string.home_guest_korean),
        GuestLanguageOption("en-US", R.string.home_guest_english),
    )

    fun option(tag: String?): GuestLanguageOption? = OPTIONS.firstOrNull { it.tag == tag }

    /** The stored override; an unknown or damaged value counts as 「跟随系统」. */
    fun stored(context: Context): String? =
        option(context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getString(KEY, null))?.tag

    /** Stores [tag] (one of [OPTIONS]); null goes back to 「跟随系统」. */
    fun set(context: Context, tag: String?) {
        val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
        val chosen = option(tag)
        if (chosen == null) prefs.remove(KEY) else prefs.putString(KEY, chosen.tag)
        prefs.apply()
    }

    /** What [GuestLocaleEnv] publishes: the override when it is a known option, else [system]. */
    fun locale(override: String?, system: Locale): Locale =
        option(override)?.let { Locale.forLanguageTag(it.tag) } ?: system

    fun systemLocale(context: Context): Locale = if (android.os.Build.VERSION.SDK_INT >= 33) {
        context.getSystemService(android.app.LocaleManager::class.java).systemLocales[0]
    } else Locale.getDefault()

    fun locale(context: Context): Locale = locale(stored(context), systemLocale(context))
}

/**
 * What the guest launcher recorded at the last session start (`guest_locale::record_result`,
 * file [FILE] in the session runtime dir `files/guest/run`): the tag it was given, the `LANG` the
 * guest got, and whether that is the `C.UTF-8` fallback. Absent until a session has started with
 * a launcher that writes it.
 */
internal data class GuestLocaleResult(val requested: String, val lang: String, val fallback: Boolean, val recordedAtMs: Long) {
    companion object {
        const val FILE = "guest_locale"
        const val FALLBACK_LANG = "C.UTF-8"
        private const val MAX_BYTES = 512L
        private val VALUE = Regex("[A-Za-z0-9_.@-]{0,64}")

        fun file(context: Context): File = File(context.filesDir, "guest/run/$FILE")

        /** Null for anything that is not exactly the launcher's format. */
        fun parse(text: String, recordedAtMs: Long): GuestLocaleResult? {
            val fields = text.lineSequence().filter { it.isNotBlank() }.mapNotNull { line ->
                line.split('=', limit = 2).takeIf { it.size == 2 }?.let { it[0] to it[1] }
            }.toMap()
            val requested = fields["requested"]?.takeIf(VALUE::matches) ?: return null
            val lang = fields["lang"]?.takeIf { it.isNotEmpty() && VALUE.matches(it) } ?: return null
            val fallback = when (fields["fallback"]) { "0" -> false; "1" -> true; else -> return null }
            return GuestLocaleResult(requested, lang, fallback, recordedAtMs)
        }

        fun read(context: Context): GuestLocaleResult? = runCatching {
            val f = file(context)
            if (!f.isFile || f.length() > MAX_BYTES) null else parse(f.readText(Charsets.UTF_8), f.lastModified())
        }.getOrNull()
    }
}

/** Copy for the guest language rows; the text lives in the copy table ([HomeUiText] guestLang*). */
internal object GuestLanguageText {
    val TITLE get() = HomeUiText.guestLangTitle
    val FOLLOW_SYSTEM get() = HomeUiText.guestLangFollowSystem
    val UNKNOWN get() = HomeUiText.guestLangUnknown
    val NEXT_SESSION get() = HomeUiText.guestLangNextSession
    val SCOPE get() = HomeUiText.guestLangScope
    val SOURCE get() = HomeUiText.guestLangSource

    /** 「跟随系统（当前 zh-CN）」 or the chosen option's label. */
    fun choice(stored: String?, system: Locale): String =
        GuestLanguage.option(stored)?.label ?: uiText(R.string.home_guest_system, FOLLOW_SYSTEM, HomeUiText.guestLangCurrent, system.toLanguageTag())

    /** The actually used `LANG`, or [UNKNOWN] without a record. */
    fun actual(result: GuestLocaleResult?, zone: ZoneId): String {
        if (result == null) return HomeUiText.guestLangActualPrefix + UNKNOWN
        val time = DateTimeFormatter.ofPattern(uiText(R.string.date_short_time), uiLocale)
            .withZone(zone).format(Instant.ofEpochMilli(result.recordedAtMs))
        val lang = when {
            !result.fallback -> result.lang + HomeUiText.guestLangAsChosen
            result.requested.isEmpty() -> result.lang + HomeUiText.guestLangFellBackNoRequest
            else -> "${result.lang}${HomeUiText.guestLangFellBackMissingPrefix} ${result.requested} ${HomeUiText.guestLangFellBackMissingSuffix}"
        }
        return uiText(R.string.home_guest_report, HomeUiText.guestLangActualPrefix, lang,
            HomeUiText.guestLangRecordedAt, time, SOURCE)
    }
}
