package com.langame.lunet

import android.app.Activity
import android.app.Application
import android.app.LocaleManager
import android.content.Context
import android.content.res.Configuration
import android.os.Build
import android.os.LocaleList
import android.util.AtomicFile
import android.util.Log
import java.io.File
import java.io.FileNotFoundException
import java.io.IOException
import java.util.Locale

/** The UI language is independent of the guest's LANG, Steam language and protocol formats. */
internal enum class AppLanguage(val tag: String) {
    Chinese("zh-Hans"), English("en");

    val other get() = if (this == Chinese) English else Chinese
    val locale: Locale = Locale.forLanguageTag(tag)

    companion object {
        fun preferred(locales: List<Locale>): AppLanguage =
            locales.firstNotNullOfOrNull { candidate -> entries.find { it.locale.language == candidate.language } }
                ?: Chinese

        fun stored(tag: String?): AppLanguage? = entries.find { it.tag == tag }
    }
}

/** On API 29–32 the runtime and crash processes must be able to read the main process's choice. */
internal class UiLanguageStore(directory: File) {
    private val file = AtomicFile(File(directory, "ui-language"))

    fun read(): AppLanguage? = try {
        AppLanguage.stored(file.openRead().use { input ->
            val bytes = ByteArray(16)
            val size = input.read(bytes)
            if (size in 1 until bytes.size) String(bytes, 0, size, Charsets.UTF_8) else null
        })
    } catch (_: FileNotFoundException) {
        null
    } catch (error: IOException) {
        Log.w("LunetLanguage", "Cannot read UI language", error)
        null
    }

    fun save(language: AppLanguage): Boolean = try {
        val output = file.startWrite()
        try {
            output.write(language.tag.toByteArray(Charsets.UTF_8))
            file.finishWrite(output)
        } catch (error: IOException) {
            file.failWrite(output)
            throw error
        }
        // AtomicFile reports some commit failures only to logcat.
        read() == language
    } catch (error: IOException) {
        Log.w("LunetLanguage", "Cannot save UI language", error)
        false
    }

    fun clear() = file.delete()
}

internal object AppLanguages {
    fun initialize(app: Application) {
        if (Build.VERSION.SDK_INT >= 33 && Application.getProcessName() == app.packageName) {
            val store = UiLanguageStore(app.noBackupFilesDir)
            store.read()?.let { previous ->
                val manager = app.getSystemService(LocaleManager::class.java)
                if (manager.applicationLocales.isEmpty) manager.applicationLocales = LocaleList(previous.locale)
                if (!manager.applicationLocales.isEmpty) store.clear()
            }
        }
        bind(app)
    }

    fun bind(context: Context) {
        uiStrings = AndroidUiStrings(localized(context).resources)
    }

    fun localized(base: Context): Context {
        val locales = base.resources.configuration.locales
        val language = if (Build.VERSION.SDK_INT >= 33) {
            val manager = base.getSystemService(LocaleManager::class.java)
            val requested = manager.applicationLocales
            preferred(if (requested.isEmpty) manager.systemLocales else requested)
        } else UiLanguageStore(base.noBackupFilesDir).read() ?: preferred(locales)
        // With Chinese in values/ and English in values-en/, a secondary en locale could otherwise
        // win over the unqualified Chinese resources. Resolve one language for all Android views.
        if (locales.size() == 1 && locales[0].language == language.locale.language) return base
        return base.createConfigurationContext(Configuration().apply { setLocale(language.locale) })
    }

    private fun preferred(locales: LocaleList) =
        AppLanguage.preferred(List(locales.size()) { locales[it] })

    /** The framework recreates the activity on API 33+. Older releases need an explicit recreate. */
    fun switch(activity: Activity): Boolean {
        val language = AppLanguage.preferred(listOf(uiLocale)).other
        if (Build.VERSION.SDK_INT >= 33) {
            activity.getSystemService(LocaleManager::class.java).applicationLocales = LocaleList(language.locale)
        } else {
            if (!UiLanguageStore(activity.noBackupFilesDir).save(language)) return false
            bind(activity.application)
            activity.recreate()
        }
        return true
    }
}

/** Supply the same language to native widgets, dialogs and the resource-backed presenters. */
abstract class LunetActivity : Activity() {
    override fun attachBaseContext(base: Context) {
        AppLanguages.bind(base.applicationContext)
        super.attachBaseContext(AppLanguages.localized(base))
    }
}
