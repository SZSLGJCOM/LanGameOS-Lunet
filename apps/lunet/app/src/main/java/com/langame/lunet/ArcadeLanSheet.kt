package com.langame.lunet

import android.text.InputFilter
import android.text.InputType
import android.text.TextUtils
import android.text.method.DigitsKeyListener
import android.view.Gravity
import android.view.View
import android.view.inputmethod.EditorInfo
import android.widget.LinearLayout
import android.widget.LinearLayout.LayoutParams as Row
import android.widget.Toast
import java.io.File
import java.util.concurrent.Executor

/** Both players select their own copy. Only the invitation crosses the activity boundary. */
internal class ArcadeLanSheet(
    private val activity: MainActivity,
    private val worker: Executor,
    private val launch: (ArcadeGame, ArcadeLan) -> Unit,
) {
    private fun text(id: Int) = activity.getString(id)

    fun choose(games: List<ArcadeGame>, selectedId: String?) {
        val initial = games.firstOrNull { it.id == selectedId } ?: games.first()
        ArcadeHall(activity, initial, games,
            if (games.size == 1) null else { pick -> picker(games, pick = pick) },
            ::create, { game -> join(game, null) }) { room, game, canJoin ->
            if (game != null) join(game, room.address, canJoin)
            else LunetSheet(activity, text(R.string.arcade_lan_other_version))
                .text(room.title).text(text(R.string.arcade_lan_pick_copy))
                .action(text(R.string.arcade_lan_game)) {
                    picker(room.candidates(games), room.board) { join(it, room.address, canJoin) }
                }.show()
        }.show()
    }

    private fun picker(games: List<ArcadeGame>, board: String? = null, pick: (ArcadeGame) -> Unit) {
        val sheet = LunetSheet(activity, text(R.string.arcade_lan_game), compact = true)
        val box = LinearLayout(activity).apply { orientation = LinearLayout.VERTICAL }
        val noResults = LunetStyle.text(activity, text(R.string.arcade_lan_no_results))
        val rows = games.map { game ->
            val file = File(game.path).name
            val row = LinearLayout(activity).apply {
                gravity = Gravity.CENTER_VERTICAL
                background = LunetStyle.interactive(activity, LunetStyle.glass, 14)
                isFocusable = true
                setPadding(dp(6), dp(6), dp(12), dp(6))
                addView(ArcadePreview(activity, game), Row(dp(80), dp(56)))
                addView(LinearLayout(activity).apply {
                    orientation = LinearLayout.VERTICAL
                    addView(LunetStyle.text(activity, game.displayTitle, 16f).apply {
                        maxLines = 2
                        ellipsize = TextUtils.TruncateAt.END
                    })
                    val subtitle = if (board == null) file else "${game.board}  ·  $file"
                    addView(LunetStyle.text(activity, subtitle, 12f,
                        if (game.board == board) LunetStyle.accent else LunetStyle.muted))
                }, Row(0, -2, 1f).apply { marginStart = dp(12) })
                setOnClickListener { sheet.dialog.dismiss(); pick(game) }
            }
            box.addView(row, Row(-1, -2).apply { topMargin = activity.dp(7) })
            row to (game.displayTitle + " " + game.board + " " + file)
        }
        if (games.size > 6) {
            sheet.view(LunetStyle.input(activity, text(R.string.arcade_lan_search)).apply {
                isSaveEnabled = false
                onTextEdited { value ->
                    val query = value.trim()
                    for ((v, title) in rows) {
                        v.visibility = if (title.contains(query, ignoreCase = true)) View.VISIBLE else View.GONE
                    }
                    noResults.visibility = if (rows.any { it.first.visibility == View.VISIBLE }) View.GONE else View.VISIBLE
                }
            })
        }
        sheet.view(box).view(noResults.apply { visibility = View.GONE }).show()
    }

    private fun create(game: ArcadeGame) {
        val pending = LunetSheet(activity, text(R.string.arcade_lan_create), compact = true)
            .text(text(R.string.arcade_lan_checking)).show()
        val app = activity.applicationContext
        worker.execute {
            val addresses = try {
                lanIpv4Addresses(app)
            } catch (_: SecurityException) {
                emptyList()
            }
            val code = ArcadeLan.newCode()
            activity.runOnUiThread {
                if (!pending.isShowing || activity.isDestroyed || activity.isFinishing) return@runOnUiThread
                pending.dismiss()
                if (addresses.size == 1) return@runOnUiThread launch(game, ArcadeLan(true, addresses.single(), code))
                val sheet = LunetSheet(activity, text(R.string.arcade_lan_create), compact = true)
                if (addresses.isEmpty()) {
                    sheet.text(text(R.string.arcade_lan_no_address))
                        .action(text(R.string.arcade_lan_retry)) { create(game) }
                } else {
                    sheet.section(text(R.string.arcade_lan_choose_address))
                    for (address in addresses) {
                        sheet.action(address) { launch(game, ArcadeLan(true, address, code)) }
                    }
                }
                sheet.show()
            }
        }
    }

    private fun join(game: ArcadeGame, discovered: String?, canJoin: () -> Boolean = { true }) {
        val address = field(R.string.arcade_lan_address, false)
        val code = field(R.string.arcade_lan_code, true)
        val sheet = LunetSheet(activity, text(R.string.arcade_lan_join), compact = true)
            .section(game.displayTitle)
        if (discovered == null) sheet.view(address)
        else sheet.text(activity.getString(R.string.arcade_lan_room_address, discovered))
        sheet.section(text(R.string.arcade_lan_guest_hint)).view(code)
        fun submit() {
            val ip = discovered ?: address.text.toString()
            val pin = code.text.toString()
            when {
                !canJoin() -> {
                    sheet.dialog.dismiss()
                    Toast.makeText(activity, R.string.arcade_hall_seat_changed, Toast.LENGTH_SHORT).show()
                }
                !ArcadeLan.validAddress(ip) -> {
                    address.requestFocus()
                    address.error = text(R.string.arcade_lan_bad_address)
                }
                !ArcadeLan.validCode(pin) -> {
                    code.requestFocus()
                    code.error = text(R.string.arcade_lan_bad_code)
                }
                else -> {
                    sheet.dialog.dismiss()
                    launch(game, ArcadeLan(false, ip, pin))
                }
            }
        }
        code.setOnEditorActionListener { _, action, _ ->
            if (action != EditorInfo.IME_ACTION_DONE) false else {
                submit()
                true
            }
        }
        sheet.action(text(R.string.arcade_lan_join), dismissBeforeAction = false) { submit() }.show()
        (if (discovered != null) code else address).requestFocus()
    }

    private fun field(label: Int, code: Boolean) = LunetStyle.input(activity, text(label)).apply {
        contentDescription = hint
        if (code) {
            inputType = InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_VARIATION_PASSWORD
        } else {
            keyListener = DigitsKeyListener.getInstance("0123456789.")
            setRawInputType(InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_FLAG_DECIMAL)
        }
        filters = arrayOf(InputFilter.LengthFilter(if (code) 6 else 15))
        imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING or
            (if (code) EditorInfo.IME_ACTION_DONE else EditorInfo.IME_ACTION_NEXT)
        isSaveEnabled = false
        importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO
    }
}
