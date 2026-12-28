package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

class BridgeErrorTest {
    @Test
    fun sessionActiveBecomesATypedExceptionWithTheOriginalMessage() {
        val wire = IllegalStateException("session_active Linux 会话正在运行，请先结束会话")
        val typed = BridgeError.typed(wire)
        assertTrue(typed is SessionActiveException)
        assertEquals("Linux 会话正在运行，请先结束会话", typed.message)
        assertSame(wire, typed.cause)
        assertSame(typed, BridgeError.typed(typed))
    }

    @Test
    fun otherFailuresStayAsTheyAre() {
        for (text in listOf("组件 wine 未安装", "space_insufficient 存储空间不足：需要 10 MB，可用 1 MB", "session_active", "session_activeX y")) {
            val e = IllegalStateException(text)
            assertSame(text, e, BridgeError.typed(e))
        }
        val none = IllegalStateException()
        assertSame(none, BridgeError.typed(none))
    }
}
