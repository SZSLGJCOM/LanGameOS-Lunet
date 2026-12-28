package com.langame.lunet

import java.io.File
import java.nio.file.Files
import java.nio.file.StandardCopyOption.ATOMIC_MOVE
import java.nio.file.StandardCopyOption.REPLACE_EXISTING

/** Readers see either the previous file or a fully written replacement, even across processes. */
internal inline fun File.replaceAtomically(write: (File) -> Unit) {
    val target = toPath().toAbsolutePath()
    Files.createDirectories(target.parent)
    val tmp = Files.createTempFile(target.parent, name, ".tmp")
    try {
        write(tmp.toFile())
        Files.move(tmp, target, ATOMIC_MOVE, REPLACE_EXISTING)
    } finally {
        Files.deleteIfExists(tmp)
    }
}
