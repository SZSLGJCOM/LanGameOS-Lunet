package com.langame.lunet

import android.content.Context
import android.net.Uri
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.AtomicFile
import org.json.JSONArray
import org.json.JSONObject
import java.security.GeneralSecurityException
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

internal data class SavedHost(
    val id: String,
    val name: String,
    val endpoint: String,
    val wolMac: String? = null,
)

/** One encrypted collection; selecting or removing a host preserves other paired identities. */
internal class GrantStore(private val context: Context) {
    private val file = AtomicFile(context.noBackupFilesDir.resolve("paired-host.enc"))
    private val header = byteArrayOf(0x4c, 0x4e, 0x47, 1)
    private val alias = "com.langame.lunet.paired-host"

    fun deviceIdentity(): JSONObject = synchronized(lock) {
        val document = readDocument()
        document.optJSONObject("identity") ?: NearbyControl.call(JSONObject().put("operation", "identity")).also {
            document.put("identity", it); writeDocument(document)
        }
    }

    fun importGrant(uri: Uri): NearbyGrant {
        val clear = NearbyGrant.readBytes(context, uri)
        return try { saveGrant(clear) } finally { clear.fill(0) }
    }

    fun saveGrant(clear: ByteArray, name: String? = null): NearbyGrant = synchronized(lock) {
        val parsed = NearbyGrant.parse(clear)
        try {
            val document = readDocument()
            val hosts = document.getJSONArray("hosts")
            val oldIndex = (0 until hosts.length()).firstOrNull { hosts.getJSONObject(it).getString("id") == parsed.hostId }
            check(oldIndex != null || hosts.length() < MAX_HOSTS) { uiText(R.string.stream_host_limit, MAX_HOSTS) }
            val oldName = oldIndex?.let { hosts.getJSONObject(it).getString("name") }
            val oldWolMac = oldIndex?.let { hosts.getJSONObject(it).optString("wolMac", "").takeIf { m -> m.isNotEmpty() } }
            val label = (name ?: oldName ?: parsed.endpoint).trim().take(64)
            require(label.isNotBlank()) { uiText(R.string.stream_host_name_empty) }
            val entry = JSONObject().put("id", parsed.hostId).put("name", label)
                .put("grant", JSONObject(clear.toString(Charsets.UTF_8)))
            if (oldWolMac != null) entry.put("wolMac", oldWolMac)
            if (oldIndex == null) hosts.put(entry) else hosts.put(oldIndex, entry)
            document.put("selected", parsed.hostId)
            writeDocument(document)
            parsed
        } catch (failure: Exception) { parsed.close(); throw failure }
    }

    fun hosts(): List<SavedHost> = synchronized(lock) {
        val hosts = readDocument().getJSONArray("hosts")
        (0 until hosts.length()).map { index ->
            val entry = hosts.getJSONObject(index)
            SavedHost(
                id = entry.getString("id"),
                name = entry.getString("name"),
                endpoint = entry.getJSONObject("grant").getString("serverEndpoint"),
                wolMac = entry.optString("wolMac", "").takeIf { it.isNotEmpty() },
            )
        }
    }

    fun updateWolMac(id: String, mac: String?): String? = synchronized(lock) {
        val normalized = mac?.trim()?.takeIf { it.isNotEmpty() }?.let {
            requireNotNull(WakeOnLan.normalizeMac(it)) { uiText(R.string.stream_mac_invalid) }
        }
        val document = readDocument()
        val entry = requireNotNull(findHost(document, id)) { uiText(R.string.stream_host_removed) }
        if (normalized == null) entry.remove("wolMac") else entry.put("wolMac", normalized)
        writeDocument(document)
        normalized
    }

    fun load(): NearbyGrant? = synchronized(lock) {
        val document = readDocument()
        findHost(document, document.optString("selected"))?.getJSONObject("grant")?.let(::parseGrant)
    }

    fun select(id: String, endpoint: String? = null): NearbyGrant = synchronized(lock) {
        val document = readDocument()
        val entry = requireNotNull(findHost(document, id)) { uiText(R.string.stream_host_removed_reselect) }
        // A freshly imported URI can update a paired host's address without replacing its
        // pinned certificate or receiver private key. TLS still verifies the saved pin.
        if (endpoint != null) entry.getJSONObject("grant").put("serverEndpoint", NearbyPairingUri.endpoint(endpoint))
        val parsed = parseGrant(entry.getJSONObject("grant"))
        try { document.put("selected", id); writeDocument(document); parsed }
        catch (failure: Exception) { parsed.close(); throw failure }
    }

    fun remove(id: String? = null) = synchronized(lock) {
        val document = readDocument()
        val selected = document.optString("selected")
        val removed = id ?: selected
        val hosts = document.getJSONArray("hosts")
        val remaining = JSONArray()
        for (index in 0 until hosts.length()) {
            val host = hosts.getJSONObject(index)
            if (host.getString("id") != removed) remaining.put(host)
        }
        if (remaining.length() == 0) {
            store().deleteEntry(alias)
            file.delete()
            check(!file.baseFile.exists()) { uiText(R.string.stream_grant_removal_failed) }
        } else {
            document.put("hosts", remaining)
            if (selected == removed) document.put("selected", remaining.getJSONObject(0).getString("id"))
            writeDocument(document)
        }
    }

    private fun findHost(document: JSONObject, id: String): JSONObject? {
        val hosts = document.getJSONArray("hosts")
        return (0 until hosts.length()).map { hosts.getJSONObject(it) }.firstOrNull { it.getString("id") == id }
    }

    private fun parseGrant(json: JSONObject): NearbyGrant {
        val clear = json.toString().toByteArray(Charsets.UTF_8)
        return try { NearbyGrant.parse(clear) } finally { clear.fill(0) }
    }

    private fun readDocument(): JSONObject {
        val clear = readEncrypted() ?: return JSONObject().put("version", 1).put("selected", "").put("hosts", JSONArray())
        val json = try { JSONObject(clear.toString(Charsets.UTF_8)) } finally { clear.fill(0) }
        if (json.has("serverEndpoint")) {
            // Preserve the existing device once when converting the former single-host store.
            val grant = parseGrant(json)
            val converted = try {
                JSONObject().put("version", 1).put("selected", grant.hostId).put("hosts", JSONArray().put(
                    JSONObject().put("id", grant.hostId).put("name", grant.endpoint).put("grant", json)))
            } finally { grant.close() }
            writeDocument(converted)
            return converted
        }
        require(json.getInt("version") == 1) { uiText(R.string.stream_host_list_invalid) }
        val hosts = json.getJSONArray("hosts")
        require(hosts.length() in 0..MAX_HOSTS) { uiText(R.string.stream_host_count_invalid) }
        val identities = HashSet<String>()
        for (index in 0 until hosts.length()) {
            val host = hosts.getJSONObject(index)
            val id = host.getString("id")
            require(identities.add(id) && host.getString("name").length in 1..64) { uiText(R.string.stream_host_id_invalid) }
            val grant = parseGrant(host.getJSONObject("grant"))
            try { require(grant.hostId == id) { uiText(R.string.stream_host_id_mismatch) } } finally { grant.close() }
        }
        require(json.getString("selected") in identities || (hosts.length() == 0 && json.getString("selected").isEmpty())) { uiText(R.string.stream_host_selection_invalid) }
        return json
    }

    private fun writeDocument(document: JSONObject) {
        val clear = document.toString().toByteArray(Charsets.UTF_8)
        try {
            require(clear.size <= MAX_CLEAR_BYTES) { uiText(R.string.stream_host_list_too_large) }
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.ENCRYPT_MODE, key(create = true)); cipher.updateAAD(header)
            val iv = cipher.iv
            check(iv.size == 12) { uiText(R.string.stream_grant_iv_invalid) }
            val encrypted = cipher.doFinal(clear)
            val stream = file.startWrite()
            try { stream.write(header); stream.write(iv); stream.write(encrypted); file.finishWrite(stream) }
            catch (failure: Exception) { file.failWrite(stream); throw failure }
        } finally { clear.fill(0) }
    }

    private fun readEncrypted(): ByteArray? {
        val encrypted = try {
            file.openRead().use { input ->
                val buffer = ByteArray(MAX_CLEAR_BYTES + 33)
                try {
                    var size = 0
                    while (size < buffer.size) {
                        val count = input.read(buffer, size, buffer.size - size)
                        if (count < 0) break
                        size += count
                    }
                    require(size in 32..MAX_CLEAR_BYTES + 32) { uiText(R.string.stream_grant_size_invalid) }
                    buffer.copyOf(size)
                } finally { buffer.fill(0) }
            }
        } catch (failure: java.io.FileNotFoundException) {
            if (file.baseFile.exists()) throw IllegalStateException(uiText(R.string.stream_grant_read_failed), failure)
            return null
        }
        require(encrypted.copyOfRange(0, 4).contentEquals(header)) { uiText(R.string.stream_grant_format_invalid) }
        return try {
            Cipher.getInstance("AES/GCM/NoPadding").run {
                init(Cipher.DECRYPT_MODE, key(create = false), GCMParameterSpec(128, encrypted, 4, 12))
                updateAAD(header); doFinal(encrypted, 16, encrypted.size - 16)
            }
        } catch (failure: GeneralSecurityException) { throw IllegalStateException(uiText(R.string.stream_grant_decrypt_failed), failure) }
    }

    private fun store() = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
    private fun key(create: Boolean): SecretKey {
        (store().getKey(alias, null) as? SecretKey)?.let { return it }
        check(create) { uiText(R.string.stream_grant_key_expired) }
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").run {
            init(KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setKeySize(256).setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).setRandomizedEncryptionRequired(true).build())
            generateKey()
        }
    }

    companion object {
        private val lock = Any()
        private const val MAX_HOSTS = 16
        private const val MAX_CLEAR_BYTES = MAX_HOSTS * 131_584
    }
}
