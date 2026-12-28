package com.langame.lunet

import android.app.Activity
import android.content.Context
import android.graphics.Color
import android.graphics.Typeface
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.view.inputmethod.EditorInfo
import android.widget.ImageButton
import android.widget.LinearLayout
import android.widget.LinearLayout.LayoutParams as Row

/** Local presentation preferences. Search, the selected game and the active filter live only in this visit. */
internal class LibraryBrowser(
    private val activity: Activity,
    private val controls: HomeActions,
    private val refresh: () -> Unit,
) {
    private val prefs = activity.getSharedPreferences("lunet-library", Context.MODE_PRIVATE)
    private val display = activity.getSharedPreferences("lunet-library-view", Context.MODE_PRIVATE)
    private fun savedCatalog() = LibraryCatalog(
        sort = LibrarySort.entries.find { it.name == display.getString("sort", null) } ?: LibrarySort.Recent,
        layout = LibraryLayout.entries.find { it.name == display.getString("layout", null) } ?: LibraryLayout.Covers,
        favorites = prefs.getStringSet("favorites", null)?.toSet().orEmpty(),
    )
    var catalog = savedCatalog()
        private set
    var selectedKey: String? = null
    var scrollY = 0
    var lastFilter = LibraryFilter.All
    val filtering get() = catalog.onlyFavorites || catalog.query.isNotBlank()

    fun restore(state: HomeNavigation) {
        selectedKey = state.selectedKey
        scrollY = state.scrollY
        catalog = catalog.copy(query = state.query, onlyFavorites = state.favoritesOnly)
    }

    fun enter(key: String?) {
        selectedKey = key
        scrollY = 0
        catalog = savedCatalog()
    }

    fun toggle(card: WallCard) {
        catalog = catalog.toggle(card)
        prefs.edit().putStringSet("favorites", catalog.favorites).apply()
    }

    fun clearFilters() = update(catalog.copy(onlyFavorites = false, query = ""))

    private fun update(value: LibraryCatalog) {
        if (value == catalog) return
        if (value.sort != catalog.sort || value.layout != catalog.layout) {
            display.edit().putString("sort", value.sort.name).putString("layout", value.layout.name).apply()
        }
        scrollY = 0
        catalog = value
        refresh()
    }

    fun favoriteButton(card: WallCard, onToggle: () -> Unit): ImageButton {
        val favorite = LunetStyle.icon(activity, R.drawable.ic_favorite, uiText(R.string.library_favorite)) {}.apply { tag = "detail-favorite" }
        fun bind() {
            val marked = card.key in catalog.favorites
            favorite.setImageResource(if (marked) R.drawable.ic_favorite_on else R.drawable.ic_favorite)
            val label = if (marked) uiText(R.string.library_unfavorite) else uiText(R.string.library_favorite)
            favorite.contentDescription = label
            favorite.tooltipText = favorite.contentDescription
            favorite.isSelected = marked
        }
        favorite.setOnClickListener { toggle(card); bind(); onToggle() }
        bind()
        return favorite
    }

    /** One contextual header replaces the system tabs. Never put two sets of shoulder targets on screen. */
    fun header(
        filter: LibraryFilter, count: Int, width: Int, back: () -> Unit, change: (LibraryFilter) -> Unit,
        components: (() -> Unit)?,
    ): View = LinearLayout(activity).apply {
        gravity = Gravity.CENTER_VERTICAL
        isBaselineAligned = false
        addView(backButton(uiText(R.string.action_back), back), Row(dp(48), dp(48)))
        if (width >= dp(675)) {
            addView(homeHeading(activity, HomeUiText.gameLibrary, 21f), Row(-2, -2).apply { marginStart = dp(6) })
            addView(LunetStyle.text(activity, count.toString(), 14f, LunetStyle.secondary),
                Row(-2, -2).apply { marginStart = dp(8); marginEnd = dp(10) })
        }
        val tabs = TabIndicatorRow(activity).apply { gravity = Gravity.CENTER }
        for (item in LibraryFilter.entries) {
            val current = item == filter
            tabs.addView(LunetStyle.text(activity, item.label, 15f, if (current) LunetStyle.accent else LunetStyle.secondary).apply {
                tag = "library-filter-${item.name.lowercase()}"
                gravity = Gravity.CENTER
                typeface = Typeface.create(Typeface.DEFAULT, if (current) 650 else 540, false)
                isSelected = current
                isFocusable = true
                maxLines = 1
                setAutoSizeTextTypeUniformWithConfiguration(10, 16, 1, TypedValue.COMPLEX_UNIT_SP)
                background = LunetStyle.interactive(activity, Color.TRANSPARENT, 10, borderColor = Color.TRANSPARENT)
                setOnClickListener { if (!current) change(item) }
            }, Row(0, -1))
        }
        tabs.select(tabs.getChildAt(filter.ordinal), animate = false)
        addView(tabs.scrollable(), Row(0, -1, 1f).apply { marginEnd = dp(6) })
        addTools(filter, components)
    }

    /** Keep store actions and catalog controls in one row under the main navigation. */
    fun storeHeader(
        filter: LibraryFilter, actions: View, count: Int, components: (() -> Unit)?,
    ): View = controls.libraryBar(actions, count.takeUnless { filtering }).apply {
        addTools(filter, components)
    }

    private fun LinearLayout.addTools(filter: LibraryFilter, components: (() -> Unit)?) {
        fun tool(icon: Int, label: String, id: String, active: Boolean = false, action: () -> Unit) =
            LunetStyle.icon(activity, icon, label, action).apply {
                tag = "library-$id"
                isSelected = active
            }
        val favorites = catalog.onlyFavorites
        addView(controls.row(
            tool(R.drawable.ic_search, uiText(R.string.library_search_games), "search", catalog.query.isNotBlank()) { search(filter) },
            tool(if (favorites) R.drawable.ic_favorite_on else R.drawable.ic_favorite,
                if (favorites) uiText(R.string.library_show_all) else uiText(R.string.library_favorites_only), "favorites", favorites) {
                update(catalog.copy(onlyFavorites = !favorites))
            },
            tool(R.drawable.ic_library_tune, uiText(R.string.library_sort_and_view), "options") { options(components) },
        ), Row(-2, -2))
    }

    fun backButton(label: String, back: () -> Unit) =
        LunetStyle.icon(activity, R.drawable.ic_back, label, back).apply {
            tag = "page-back"
        }

    fun search(filter: LibraryFilter) {
        val input = LunetStyle.input(activity, uiText(R.string.library_search_hint)).apply {
            tag = "library-query"
            imeOptions = EditorInfo.IME_ACTION_SEARCH or EditorInfo.IME_FLAG_NO_EXTRACT_UI
            setText(catalog.query)
            setSelection(text.length)
        }
        fun submit() = update(catalog.copy(query = input.text.toString().trim()))
        val title = if (filter == LibraryFilter.All) uiText(R.string.library_search_games) else uiText(R.string.library_search_source, filter.label)
        val sheet = LunetSheet(activity, title, compact = true)
            .view(input).action(uiText(R.string.library_search), icon = R.drawable.ic_search) { submit() }
        if (catalog.query.isNotBlank()) sheet.action(uiText(R.string.library_clear_search)) { update(catalog.copy(query = "")) }
        input.setOnEditorActionListener { _, action, _ ->
            if (action != EditorInfo.IME_ACTION_SEARCH) false else {
                sheet.dialog.dismiss()
                submit()
                true
            }
        }
        sheet.show()
        input.requestFocus()
        if (!LunetStyle.gamepadNavigation) input.post {
            if (input.isShown) activity.getSystemService(android.view.inputmethod.InputMethodManager::class.java)
                ?.showSoftInput(input, 0)
        }
    }

    private fun options(components: (() -> Unit)?) {
        val sheet = LunetSheet(activity, HomeUiText.gameLibrary, compact = true).section(uiText(R.string.library_sort))
        LibrarySort.entries.forEach { sort ->
            sheet.action(sort.label, selected = sort == catalog.sort) { update(catalog.copy(sort = sort)) }
        }
        sheet.section(uiText(R.string.library_layout))
        LibraryLayout.entries.forEach { layout ->
            sheet.action(layout.label, selected = layout == catalog.layout) { update(catalog.copy(layout = layout)) }
        }
        if (components != null) sheet.section(uiText(R.string.library_manage))
        components?.let { sheet.action(HomeUiText.needComponentsTitle, icon = R.drawable.ic_package, action = it) }
        sheet.show()
    }
}

/** An import keeps running across library changes. Its progress never resizes the toolbar. */
internal class LibraryImportControls(
    activity: Activity,
    val kind: TitleSource,
    private val start: View,
    controls: HomeActions,
    onCancel: () -> Unit,
) {
    private val label = HomeImport.importButton(kind, null, null, false).text
    private val progress = LunetStyle.text(activity, "", 14f, LunetStyle.secondary).apply {
        tag = "import-progress"
        maxLines = 2
        ellipsize = android.text.TextUtils.TruncateAt.END
        accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
    }
    private val cancel = LunetStyle.icon(activity, R.drawable.ic_close, HomeUiText.importCancel, onCancel).apply {
        tag = "import-cancel"
        controls.bind(this, HomeUiText.importCancel)
    }
    val status = LinearLayout(activity).apply {
        gravity = Gravity.CENTER_VERTICAL
        addView(progress, Row(0, -2, 1f))
        addView(cancel, Row(dp(LunetStyle.TOOL_DP), dp(LunetStyle.TOOL_DP)))
        visibility = View.GONE
    }

    fun focusTarget(): View? {
        if (!status.isShown) return null
        return when (HomeImport.noticeFocus(!cancel.isEnabled)) {
            ImportNoticeFocus.Cancel -> cancel
            ImportNoticeFocus.Progress -> progress
        }
    }

    fun update(job: TitleSource?, text: String?, cancelling: Boolean) {
        val state = HomeImport.importButton(kind, job, text, cancelling)
        val moveFocus = (start.hasFocus() && !state.enabled) || (cancel.hasFocus() && cancelling)
        status.visibility = if (job == null) View.GONE else View.VISIBLE
        val description = if (state.opens != null) HomeUiText.importNoticeOpen else label
        if (start.contentDescription != description) {
            start.contentDescription = description
            start.tooltipText = description
            if (start is android.widget.TextView) start.text = description
        }
        start.isEnabled = state.enabled
        start.alpha = if (state.enabled) 1f else LunetStyle.disabledAlpha
        if (job == null) return
        progress.text = if (cancelling) HomeUiText.importCancelling else state.text
        progress.isFocusable = cancelling
        progress.isFocusableInTouchMode = cancelling && LunetStyle.gamepadNavigation
        cancel.isEnabled = !cancelling
        cancel.alpha = if (cancelling) LunetStyle.disabledAlpha else 1f
        if (moveFocus) focusTarget()?.requestFocus()
    }
}
