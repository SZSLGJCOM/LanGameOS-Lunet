package com.langame.lunet

import android.content.res.Resources
import java.util.Locale
import java.util.ServiceLoader

/** Resource access for presenters, session workers and formatters that do not own a View. */
internal interface UiStrings {
    val locale: Locale
    fun string(id: Int): String
    fun quantity(id: Int, count: Int): String
}

internal class AndroidUiStrings(private val resources: Resources) : UiStrings {
    override val locale: Locale get() = resources.configuration.locales[0]
    override fun string(id: Int) = resources.getString(id)
    override fun quantity(id: Int, count: Int) = resources.getQuantityString(id, count)
}

// Application binds in every Android process. Local JVM tests supply a catalog from the same XML.
@Volatile
internal var uiStrings: UiStrings? = null
private val standaloneStrings by lazy {
    checkNotNull(ServiceLoader.load(UiStrings::class.java).singleOrNull()) {
        "Bind the application resources before accessing UI strings"
    }
}
private val strings get() = uiStrings ?: standaloneStrings

internal val uiLocale: Locale get() = strings.locale

internal fun uiText(id: Int): String = strings.string(id)

internal fun uiText(id: Int, vararg args: Any?): String = strings.run {
    string(id).format(locale, *args)
}

/** As in Resources.getQuantityString, pass count again when the text includes the number. */
internal fun uiQuantity(id: Int, count: Int, vararg args: Any?): String = strings.run {
    val pattern = quantity(id, count)
    if (args.isEmpty()) pattern else pattern.format(locale, *args)
}
