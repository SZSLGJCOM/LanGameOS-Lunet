package com.langame.lunet

/** 「播放详情」 text rules (pure): the failure card's title line is drawn bold. */
internal object PlaybackDetailsText {
    /**
     * Character range of [title] when it is a whole line of [text] (the card's first line; the
     * endpoint line may come before it); null when absent, so a stale title never bolds anything.
     */
    fun titleRange(text: String, title: String?): IntRange? {
        if (title.isNullOrEmpty()) return null
        var start = 0
        for (line in text.split('\n')) {
            if (line == title) return start until start + title.length
            start += line.length + 1
        }
        return null
    }
}
