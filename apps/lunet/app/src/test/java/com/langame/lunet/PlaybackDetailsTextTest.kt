package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class PlaybackDetailsTextTest {
    private val card = StreamFailureText.forClient(StreamFailureText.TIMEOUT)

    @Test
    fun boldsTheCardTitleLineAfterTheEndpoint() {
        val text = "192.168.1.20:47990\n" + StreamFailureText.cardText(card) + "\n\n" + HomeUiText.streamRawInfo + "x"
        val range = PlaybackDetailsText.titleRange(text, card.title)!!
        assertEquals(card.title, text.substring(range))
        assertEquals("192.168.1.20:47990\n".length, range.first)
    }

    @Test
    fun noTitleOrAStaleOneBoldsNothing() {
        assertNull(PlaybackDetailsText.titleRange("正在准备播放画面", null))
        assertNull(PlaybackDetailsText.titleRange("正在准备播放画面", card.title))
        // Only a whole line counts, not the same words inside a longer line.
        assertNull(PlaybackDetailsText.titleRange("串流已停止：" + card.title + "：步骤", card.title))
    }
}
