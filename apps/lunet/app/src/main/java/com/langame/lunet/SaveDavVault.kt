package com.langame.lunet

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.security.GeneralSecurityException
import java.security.KeyStore
import java.util.Base64
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/** Only the encrypted URL and credentials live in save-sync-v1. Deleting a binding removes its
 * ciphertext. Associated data prevents swapping credentials across games or save folders. */
internal object SaveDavVault {
    private const val ALIAS = "lunet.save.webdav.v1"

    private fun key(create: Boolean): SecretKey {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (store.getKey(ALIAS, null) as? SecretKey)?.let { return it }
        check(create) { uiText(R.string.saves_dav_expired) }
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").run {
            init(KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setKeySize(256).setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).build())
            generateKey()
        }
    }

    fun seal(login: SaveDavLogin, scope: String): String = encrypt(login, scope, key(true))

    fun unseal(data: String, scope: String): SaveDavLogin = try {
        decrypt(data, scope, key(false))
    } catch (_: GeneralSecurityException) {
        error(uiText(R.string.saves_dav_decrypt_failed))
    }

    internal fun encrypt(login: SaveDavLogin, scope: String, key: SecretKey): String {
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, key)
        cipher.updateAAD(scope.toByteArray())
        check(cipher.iv.size == 12) { uiText(R.string.saves_dav_random_failed) }
        // Login validation forbids control characters, including the separator.
        val clear = "${login.directory}\n${login.username}\n${login.password}".toByteArray()
        return try { Base64.getEncoder().encodeToString(cipher.iv + cipher.doFinal(clear)) }
        finally { clear.fill(0) }
    }

    internal fun decrypt(data: String, scope: String, key: SecretKey): SaveDavLogin {
        val encrypted = Base64.getDecoder().decode(data)
        require(encrypted.size > 28) { uiText(R.string.saves_dav_damaged) }
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, encrypted, 0, 12))
        cipher.updateAAD(scope.toByteArray())
        val clear = cipher.doFinal(encrypted, 12, encrypted.size - 12)
        return try {
            val (url, username, password) = clear.decodeToString().split('\n')
            SaveDavLogin(url, username, password)
        } finally { clear.fill(0) }
    }
}
