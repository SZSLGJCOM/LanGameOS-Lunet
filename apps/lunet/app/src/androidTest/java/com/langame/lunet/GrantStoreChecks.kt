package com.langame.lunet

import android.content.Context
import android.net.Uri

/** Exercises AndroidKeyStore and real authenticated ciphertext, never logs plaintext. */
internal fun verifyGrantStorage(context: Context) {
    val store = GrantStore(context)
    val file = context.noBackupFilesDir.resolve("paired-host.enc")
    val saved = file.readBytes()
    check(!saved.toString(Charsets.ISO_8859_1).contains("clientPrivateKeyPkcs8Der"))
    val invalid = context.filesDir.resolve("invalid-grant.json")
    try {
        invalid.writeText("{}")
        check(runCatching { store.importGrant(Uri.fromFile(invalid)) }.isFailure)
        check(file.readBytes().contentEquals(saved)) { "Invalid import overwrote the saved host" }
        val source = org.json.JSONObject(context.filesDir.resolve("nearby-grant.json").readText())
        for (badCapabilities in listOf(
            org.json.JSONObject().put("version", 1).put("allowGamepadInput", false).put("allowKeyboardMouseInput", "true"),
            org.json.JSONObject().put("version", 1.5).put("allowGamepadInput", false).put("allowKeyboardMouseInput", true),
        )) {
            source.put("inputCapabilities", badCapabilities)
            invalid.writeText(source.toString())
            check(runCatching { store.importGrant(Uri.fromFile(invalid)) }.isFailure)
            check(file.readBytes().contentEquals(saved)) { "Invalid capabilities overwrote the saved host" }
        }
        val corrupt = saved.copyOf()
        corrupt[corrupt.lastIndex] = (corrupt.last().toInt() xor 1).toByte()
        file.writeBytes(corrupt)
        check(runCatching { store.load()?.close() }.isFailure) { "Unauthenticated ciphertext was accepted" }
        file.writeBytes(saved)
        val restored = requireNotNull(store.load())
        restored.close()
        store.importGrant(Uri.fromFile(context.filesDir.resolve("nearby-grant.json"))).close()
        val replaced = file.readBytes()
        check(!replaced.copyOfRange(4, 16).contentEquals(saved.copyOfRange(4, 16))) { "GCM IV was reused" }
        val first = requireNotNull(store.load()).use { it.hostId }
        val second = org.json.JSONObject(context.filesDir.resolve("nearby-grant.json").readText())
            .put("hostCertificateFingerprint", "second-fixture-host").put("serverEndpoint", "192.168.1.222:4443")
        val bytes = second.toString().toByteArray(Charsets.UTF_8)
        try { store.saveGrant(bytes, "客厅电脑").close() } finally { bytes.fill(0) }
        check(store.hosts().size == 2) { "Adding a host replaced the prior pairing" }
        store.select(first).use { check(it.hostId == first) }
        check(requireNotNull(store.load()).use { it.hostId } == first) { "Host selection was not restored" }
        store.remove("second-fixture-host")
        check(store.hosts().single().id == first) { "Removing one host removed another identity" }
        val material = org.json.JSONObject(context.filesDir.resolve("nearby-grant.json").readText())
        val pairing = NearbyControl.pairedIdentity(DiscoveredHost("客厅电脑", "192.168.1.222:4443", "pairing-only"),
            org.json.JSONObject().put("clientDeviceId", material.getString("subscriberId"))
                .put("clientCertificateDer", material.getString("clientCertificateDer"))
                .put("clientPrivateKeyPkcs8Der", material.getString("clientPrivateKeyPkcs8Der")))
        try { store.saveGrant(pairing, "客厅电脑").use { check(it.target == null && it.interactivePairing) } }
        finally { pairing.fill(0) }
        requireNotNull(store.load()).use { check(it.target == null) { "Pairing invented a negotiated video target" } }
        store.remove("pairing-only")
        check(store.hosts().single().id == first)
    } finally {
        // Retain only authenticated ciphertext for the subsequent app journey.
        file.writeBytes(saved)
        check(invalid.delete())
    }
}
