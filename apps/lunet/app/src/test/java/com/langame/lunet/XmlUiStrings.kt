package com.langame.lunet

import org.w3c.dom.Element
import java.io.File
import java.util.Locale
import javax.xml.parsers.DocumentBuilderFactory

/** The local JVM has R IDs but no AssetManager. Read the same values that are packaged by AAPT. */
internal class XmlUiStrings(private val language: AppLanguage = AppLanguage.Chinese) : UiStrings {
    override val locale: Locale = language.locale
    val values = linkedMapOf<String, Map<String, String>>()
    private val names = mutableMapOf<Int, String>()

    init {
        val root = listOf(File("src/main/res"), File("app/src/main/res")).first { it.isDirectory }
        val folder = root.resolve(if (language == AppLanguage.English) "values-en" else "values")
        val parser = DocumentBuilderFactory.newInstance().apply {
            setFeature("http://apache.org/xml/features/disallow-doctype-decl", true)
        }.newDocumentBuilder()
        for (file in folder.listFiles().orEmpty().filter { it.extension == "xml" }) {
            val document = parser.parse(file)
            for (type in listOf("string", "plurals")) {
                val nodes = document.getElementsByTagName(type)
                val ids = if (type == "string") R.string::class.java else R.plurals::class.java
                for (i in 0 until nodes.length) {
                    val element = nodes.item(i) as Element
                    if (element.getAttribute("translatable") == "false") continue
                    val name = element.getAttribute("name")
                    val id = ids.getField(name).getInt(null)
                    val key = "$type/$name"
                    check(names.put(id, key) == null) { "Duplicate $key" }
                    values[key] = if (type == "string") mapOf("other" to decode(element)) else {
                        val items = element.getElementsByTagName("item")
                        (0 until items.length).associate {
                            val item = items.item(it) as Element
                            item.getAttribute("quantity") to decode(item)
                        }
                    }
                }
            }
        }
    }

    private fun decode(element: Element) = element.textContent
        .replace("\\n", "\n").replace("\\u0020", " ").replace("\\'", "'").replace("\\\"", "\"")

    override fun string(id: Int): String = values.getValue(names.getValue(id)).getValue("other")

    override fun quantity(id: Int, count: Int): String {
        val forms = values.getValue(names.getValue(id))
        return if (language == AppLanguage.English && count == 1) forms.getValue("one") else forms.getValue("other")
    }
}

internal fun <T> withUiStrings(catalog: UiStrings, action: () -> T): T {
    val previous = uiStrings
    uiStrings = catalog
    return try { action() } finally { uiStrings = previous }
}
