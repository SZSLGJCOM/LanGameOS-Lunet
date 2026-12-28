package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Exercises the production [HomeImportSaf.epicAppNames] core overload (same function the
 * ContentResolver adapter calls). Not a HEAD ContentResolver / Provider e2e.
 */
class HomeImportSafTest {
    private val root = "tree-root"
    private val manifestsId = "doc-manifests"

    private fun child(id: String, name: String, dir: Boolean) = Triple(id, name, dir)

    private fun names(
        listChildren: (String) -> List<Triple<String, String, Boolean>>?,
        appNameFromItem: (String) -> String? = { null },
    ): List<String>? = HomeImportSaf.epicAppNames(root, listChildren, appNameFromItem)

    @Test
    fun rootNullListing_isUnreadableNotEmpty() {
        assertNull(names({ null }))
    }

    @Test
    fun manifestsChildNullListing_isUnreadableNotEmpty() {
        val rootKids = listOf(child(manifestsId, LocalGameImports.EPIC_MANIFESTS, true))
        assertNull(
            names({ parent ->
                when (parent) {
                    root -> rootKids
                    manifestsId -> null
                    else -> error("unexpected parent $parent")
                }
            }),
        )
    }

    @Test
    fun emptyRootListing_isEmptyNotUnreadable() {
        assertEquals(emptyList<String>(), names({ emptyList() }))
    }

    @Test
    fun rootWithoutManifestsDirectory_isEmpty() {
        val rootKids = listOf(
            child("f1", "readme.txt", false),
            child("d1", "NotManifests", true),
        )
        assertEquals(emptyList<String>(), names({ if (it == root) rootKids else emptyList() }))
    }

    @Test
    fun epicPreflightUsesTheSameManifestFolderAndLooseItemsAsTheCopy() {
        val loose = child("loose", "Loose.item", false)
        assertEquals(listOf("loose"), names({ listOf(loose) }) { it })
        val rootKids = listOf(loose, child(manifestsId, "manifests", true))
        assertEquals(listOf("nested"), names({ parent ->
            if (parent == root) rootKids else listOf(child("nested", "Nested.ITEM", false))
        }) { it })
    }

    @Test
    fun manifestsDirectoryWithEmptyItemListing_isEmpty() {
        val rootKids = listOf(child(manifestsId, LocalGameImports.EPIC_MANIFESTS, true))
        assertEquals(
            emptyList<String>(),
            names({ parent ->
                when (parent) {
                    root -> rootKids
                    manifestsId -> emptyList()
                    else -> error("unexpected parent $parent")
                }
            }),
        )
    }

    @Test
    fun manifestsItemsAllFiltered_isEmptyNotUnreadable() {
        val rootKids = listOf(child(manifestsId, LocalGameImports.EPIC_MANIFESTS, true))
        val items = listOf(
            child("dir", "skip-dir.item", true),
            child("txt", "notes.txt", false),
            child("empty", "Empty.item", false),
        )
        val got = names(
            listChildren = { parent ->
                when (parent) {
                    root -> rootKids
                    manifestsId -> items
                    else -> error("unexpected parent $parent")
                }
            },
            appNameFromItem = { id ->
                when (id) {
                    "empty" -> null
                    else -> error("should not open $id")
                }
            },
        )
        assertEquals(emptyList<String>(), got)
    }

    @Test
    fun listChildrenThrow_propagatesAndIsNotEmptySuccess() {
        assertThrows(IllegalStateException::class.java) {
            names({ throw IllegalStateException("provider denied") })
        }
        val wrapped = runCatching { names({ throw IllegalStateException("provider denied") }) }.getOrNull()
        assertNull(wrapped)
    }

    @Test
    fun singleItemThrow_isSkipped_otherValidNameKept() {
        val rootKids = listOf(child(manifestsId, LocalGameImports.EPIC_MANIFESTS, true))
        val items = listOf(
            child("bad", "Bad.ITEM", false),
            child("good", "Good.item", false),
            child("dir", "skip-dir.item", true),
            child("txt", "notes.txt", false),
        )
        val got = names(
            listChildren = { parent ->
                when (parent) {
                    root -> rootKids
                    manifestsId -> items
                    else -> error("unexpected parent $parent")
                }
            },
            appNameFromItem = { id ->
                when (id) {
                    "bad" -> throw IllegalArgumentException("parse boom")
                    "good" -> "Fortune"
                    else -> error("should not open $id")
                }
            },
        )
        assertEquals(listOf("Fortune"), got)
        assertTrue(DirectTitleIds.isValid("Fortune"))
    }
}
