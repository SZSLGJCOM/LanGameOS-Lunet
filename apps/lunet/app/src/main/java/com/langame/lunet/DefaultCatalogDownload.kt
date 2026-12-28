package com.langame.lunet

import java.io.FilterInputStream
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import javax.net.ssl.HttpsURLConnection
import javax.net.ssl.SSLException

/** Small, non-resumable setup document. Never follow a redirect beyond the approved hosts. */
internal object DefaultCatalogDownload {
    private const val TIMEOUT_MS = 8_000
    private const val BUDGET_NS = 25_000_000_000L

    fun fetch(
        source: DefaultCatalogPolicy.RemoteCatalogSource,
        cancelled: () -> Boolean,
        open: (URL) -> HttpURLConnection = { it.openConnection() as HttpsURLConnection },
        pause: (Long) -> Unit = Thread::sleep,
    ): String {
        val selected = DefaultCatalogPolicy.choose(false, false, source)
        val target = URL(checkNotNull(selected.remoteUrl) { ComponentSetupText.defaultSetupRejected })
        val start = System.nanoTime()
        fun checkActive() {
            if (cancelled()) throw DownloadCancelled()
            check(System.nanoTime() - start < BUDGET_NS) { uiText(R.string.setup_default_timeout) }
        }
        var retried = false
        while (true) {
            checkActive()
            try {
                val connection = ComponentDownload.open(target, allowRedirect = {
                    DefaultCatalogPolicy.validateConfiguredRemoteUrl(it.toString(), source.trustedHosts).allowed
                }) {
                    checkActive()
                    open(it).apply {
                        connectTimeout = TIMEOUT_MS
                        readTimeout = TIMEOUT_MS
                        useCaches = false
                        setRequestProperty("Accept", "application/json")
                        setRequestProperty("Accept-Encoding", "identity")
                    }
                }
                try {
                    val status = connection.responseCode
                    checkActive()
                    if (DownloadRetry.transientStatus(status)) throw DownloadInterrupted(uiText(R.string.setup_default_unavailable, status))
                    check(status !in 300..399) { ComponentSetupText.defaultSetupRejected }
                    check(status == HttpURLConnection.HTTP_OK) { uiText(R.string.setup_default_http_error, status) }
                    val declaredSize = connection.contentLengthLong
                    check(declaredSize <= SetupConfigInput.MAX_BYTES) { uiText(R.string.setup_default_too_large) }
                    val document = object : FilterInputStream(connection.inputStream) {
                        override fun read(buffer: ByteArray, offset: Int, length: Int): Int {
                            checkActive()
                            return super.read(buffer, offset, length)
                        }
                    }.use(SetupConfigInput::read)
                    if (declaredSize >= 0 && document.toByteArray().size.toLong() != declaredSize) {
                        throw DownloadInterrupted(uiText(R.string.setup_default_length_mismatch))
                    }
                    return document
                } finally {
                    connection.disconnect()
                }
            } catch (error: IOException) {
                checkActive()
                if (retried || error is SSLException || !DownloadRetry.retryable(error)) {
                    // Network exceptions may contain query strings. Never echo them in the UI.
                    throw IllegalStateException(uiText(R.string.setup_default_failed), error)
                }
                retried = true
                pause(DownloadRetry.delayMs(1))
            }
        }
    }
}
