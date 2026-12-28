package com.langame.lunet

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RectF
import kotlin.math.roundToInt

internal fun arcadeSeatColor(seat: Int) = if (seat == 1) LunetStyle.accentStrong else LunetStyle.muted

/** LAN facing right. The near hand grips the stick and the far hand reaches the buttons. */
internal object ArcadePlayerArt {
    private val lan = arrayOf(
        "................########................................",
        ".............###WWwwwwWW###.............................",
        "............#WWwwwwwwwwwWWW##...........................",
        "..........##WWWwwwwwwwwwwwwWW#..........................",
        ".........#WWWwwwwwwwwwwwwwwwWW#.........................",
        ".........#WWwwwwwwwwwwwwwwwwWwp#........................",
        "........#WWWwwwwwwwwwwwwwwwwwwp#........................",
        "........#WWwwwwwwwwwwwwwwwwwwwwp#.......................",
        ".......#WWwwwwwwwwwwwwwwwwwwwwwp####....................",
        ".......#WwwwwwwwwwwwwwwwwwwwwwwwWWWW##..................",
        ".....##WWwwwwwwwwwwwwwwwwwwwwwwWWWWWWW#.................",
        "...##WWWWwwwwwwwwwwwwwwwwwwwwwwwwwwwWWW#................",
        "..#WWWWWwwwwwwwwwwwwwwwwwwwwwwwwwwwwwWW#................",
        "..#WWWwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwWW#...............",
        ".#WWWwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwW#...............",
        ".#WWwwwwwwwwwwwwwwwwwwwwwwwkkwwwwwwkwwWwp#..............",
        "#WWWwwwwwwwwwwwwwwwwwwwwwwkKKkwwwwkKkwwwp#..............",
        "#WWwwwwwwwwwwwwwwwwwwwwwwwKKKKwwwwKKKwwwp#..............",
        "#WWwwwwwwwwwwwwwwwwwwwwwwwKKKKwwwwKKKwwwp#..............",
        "#WpwwwwwwwwwwwwwwwwwwwwwwwKKKKwwwwKKKwwwp#..............",
        "#HppwwwwwwwwwwwwwwwwwwwwwwkKKkwwwwKKkwwpp#..............",
        "#Rpppwwwwwwwwwwwwwwwwwwwwwwkkwwwwwwkwwppc#..............",
        ".#Hpppppwwwwwwwwwwwwwwwwwwwwwwwwwwwwpppc#...............",
        ".#Rccppppppwwwwwwwwwwwwwwwwwwwwwwpppppcc#...............",
        "..#Rcccpppppppppwwwwwwwwwwwwwwpppppppcc#................",
        "...#Rcccccppppppppppppppppppppppppcccc#.................",
        "....#RRcccccccccppppppppppppccccccccc#..................",
        ".....##RRbbcccccccccccccccccccccbb##....................",
        "......####RRbbbbbbbbbbbbbbbbbbb###......................",
        ".....#VVBB###aabbbbbbbbbbbaa###.........................",
        "....#VBVVVBBB################...........................",
        "....#BNNBNNBBB#######NNNNNBVD###........................",
        "....#VBBNNNNN#BVVVBBB#NNNNBpcD#BBB###...................",
        ".....#VHHTTT#VHTTTTtBB#NNNBVbD#VVVVVV####...............",
        ".....#Bttttt#BHTTTTTtBB#NNBbcD#BBBBBBBBBV###............",
        "......#Dooo#VHTTTTTTTtBN#NBBpD#BBBBBBBBBB#To########....",
        ".....#VBBBD#BNtttTTTTTBNN#BBcD#BBBBBBBBBN#HTt#WWWwww##..",
        ".....#BBNNN#BNNootttTTTBBN#####NNN###NNNN#Tt#WWwwwwwww#.",
        "......#BNNN#BNNNootttTTTTTBND###N#WWw#NNN#to#Wwwwwwwwpw#",
        ".......##NN#BNNNNoottttTTTTD#HTD#WWwwp###D#o#pwwwwwpwpp#",
        ".......#V###BBNNNNooottttttD#TtD#Wwwwwwwp#DD#bpwwpp#pc#.",
        ".......#VBNN#BBNNNNoootttttD#TtD#pwwwwwpp###.#bccc#.##..",
        ".......#VBNN#VBBBNNNNNoooooD#TtD#pwwwwwcc#....####......",
        ".......#BNNNN#VBBBBNNNNNNNND#toD#cpwwwwpp#..............",
        ".......#BNNNNN#BBBNDDDDDDDDD#oD###bcccccb#..............",
        ".......#BNNNNDD##NNNDDDDDDDD###...######................",
        ".......#BBBNNNNNN###########............................",
        "........#RHTTTTTTTTttto##################...............",
        ".........#DoooooooooD##WWWWWWW##pppppppcc##.............",
        ".........#############wwwwwwwwWW#pppppppppc#............",
        ".........#bbccccppwwwwwwwwwwwwWwp#pppppppppc#...........",
        ".........#bcppwwwwwwwwwwwwwwwwwwp#pppppppppc#...........",
        ".........#bcpwwwwwwwwwwwwwwwwwwwp#pppppppppc#...........",
        "..........#bcpwwwwwwwwwwwwwwwwwwp#ppppppppcc#...........",
        "...........#bbccppppppwwwwwwwwwwp#bbcccccccc#...........",
        "............##abbbcccccccppppppwp##abccccccc#...........",
        "..............########abcccppppwp#..#abcccpc#...........",
        "......................###bcppwwwp#..#abcccpc#...........",
        "........................#bcppwwwp#..#bccccpc#...........",
        "........................#bcwwwwwp#..#bccpppp##..........",
        "........................#bcwwwwwp#..#bccpppppp##........",
        "........................#bcwwwwwp#..#bbcccccccc#........",
        "........................#bcwwwwwww#..#abbbbbbba#........",
        "........................#bcwwwwwwww#..#########.........",
        "........................#bcpwwwwwwwwW#..................",
        "........................#bcpwwwwwwwwWp#.................",
        "........................#bccpppppppppc#.................",
        ".........................#abcccccccbb#..................",
        "..........................###########...................",
    )

    private val knob = arrayOf(
        "..####..",
        ".#HHTT#.",
        "#HWHTTT#",
        "#HHTTTT#",
        "#TTTTtt#",
        "#TTTttt#",
        ".#ttoo#.",
        "..####..",
        "...#b#..",
    )

    private class Team(seat: Int) {
        val player = sprite(lan, seat)
        val stick = sprite(knob, seat)
    }

    private val host = Team(1)
    private val guest = Team(2)
    private val frame = RectF(0f, 0f, lan.first().length.toFloat(), lan.size.toFloat())
    private val grip = RectF(33f, 30f, 41f, 39f)
    private val pixels = Paint().apply { isFilterBitmap = false }

    fun draw(canvas: Canvas, seat: Int, wide: Boolean, progress: Float) = with(canvas) {
        val team = if (seat == 1) host else guest
        val step = if (wide) 2.75f else 1.75f
        save()
        // Mirror about the point where the player sits, at (20, 56) in the grid.
        scale(if (seat == 1) step else -step, step)
        translate(-20f, -56f)

        // The stick stays on the deck as the hand arrives between the stem and knob.
        pixels.color = LunetStyle.background
        drawOval(33f, 41.5f, 41f, 44.5f, pixels)
        pixels.color = LunetStyle.accent
        drawRect(36f, 37f, 38f, 43f, pixels)
        if (progress > 0f) {
            save()
            translate(0f, (progress - 1f) * 8f)
            pixels.alpha = (progress * 255).roundToInt()
            drawBitmap(team.player, null, frame, pixels)
            restore()
        }
        pixels.alpha = 255
        drawBitmap(team.stick, null, grip, pixels)
        restore()
    }

    private fun sprite(rows: Array<String>, seat: Int): Bitmap {
        val width = rows.first().length
        val second = seat == 2
        val colors = IntArray(width * rows.size) { i ->
            when (val pixel = rows[i / width][i % width]) {
                '.' -> 0
                '#' -> LunetStyle.background
                'K' -> LunetStyle.panel
                'k' -> 0xff464646.toInt()
                'W' -> 0xffffffff.toInt()
                'w' -> LunetStyle.foreground
                'p' -> 0xffdedede.toInt()
                'c' -> LunetStyle.secondary
                'b' -> LunetStyle.muted
                'a' -> 0xff8c8c8c.toInt()
                'V' -> 0xff747474.toInt()
                'B' -> 0xff505050.toInt()
                'N' -> 0xff303030.toInt()
                'D' -> 0xff1c1c1c.toInt()
                'H' -> if (second) LunetStyle.accent else 0xffffffff.toInt()
                'T' -> arcadeSeatColor(seat)
                't' -> if (second) 0xff777777.toInt() else LunetStyle.secondary
                'o' -> if (second) 0xff454545.toInt() else 0xff888888.toInt()
                'R' -> if (second) 0xff686868.toInt() else 0xff989898.toInt()
                else -> error("Unknown arcade sprite color $pixel")
            }
        }
        return Bitmap.createBitmap(colors, width, rows.size, Bitmap.Config.ARGB_8888)
    }
}
