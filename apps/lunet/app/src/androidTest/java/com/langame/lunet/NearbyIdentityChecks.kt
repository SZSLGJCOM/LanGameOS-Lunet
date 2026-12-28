package com.langame.lunet

import android.util.Base64
import org.json.JSONObject
import java.security.MessageDigest

internal fun verifyNearbyIdentityBridge() {
    val identity = NearbyControl.call(JSONObject().put("operation", "identity"))
    val certificate = Base64.decode(identity.getString("clientCertificateDer"), Base64.NO_WRAP)
    val privateKey = Base64.decode(identity.getString("clientPrivateKeyPkcs8Der"), Base64.NO_WRAP)
    try {
        val digest = MessageDigest.getInstance("SHA-256").digest(certificate).joinToString("") { "%02x".format(it) }
        check(identity.getString("clientFingerprint") == digest) { "Native Nearby fingerprint does not match the generated certificate" }
        check(java.util.UUID.fromString(identity.getString("clientDeviceId")).toString() == identity.getString("clientDeviceId"))
        check(privateKey.isNotEmpty())
        check(NativeBridge.inputPermissions(0) == 0)
        check(runCatching { NativeBridge.requestVideoRecovery(0) }.isFailure)
    } finally { certificate.fill(0); privateKey.fill(0) }
}
