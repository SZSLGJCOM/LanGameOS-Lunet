package com.langame.lunet

/**
 * One failure card: what happened, in plain words, and what to do next.
 *
 * [phoneVisible] says whether the phone can tell this case apart by itself. Host codes
 * ([StreamFailureText.host]) reach the phone only from a new enough host: a host whose startup
 * failed answers the phone's LAN status probe after a connect timeout (the native failure code
 * is then the host code), and warnings arrive over `lunet-direct/2` (`HOST_WARNINGS`). With an
 * older host the phone sees [phoneSees] instead. [warning] cases do not stop the stream.
 */
internal data class StreamFailureCopy(
    val code: String,
    private val titleText: () -> String,
    private val bodyText: () -> String,
    private val stepTexts: List<() -> String>,
    val phoneVisible: Boolean,
    val phoneSees: String? = null,
    val warning: Boolean = false,
) {
    val title: String get() = titleText()
    val body: String get() = bodyText()
    val nextSteps: List<String> get() = stepTexts.map { it() }
}

/**
 * Failure text table of the streaming screen. Client codes come from
 * `crates/lunet-core/src/stream_failure.rs` ([StreamHudNative.lastFailure]); host codes are the
 * `HostErrorCode` kebab-case identifiers of `lunet-host status`, kept here so both ends use the
 * same words from [HomeUiText].
 */
internal object StreamFailureText {
    const val TIMEOUT = "timeout"
    const val NOT_PAIRED = "not-paired"
    const val TRUST_REVOKED = "trust-revoked"
    const val HOST_IDENTITY_CHANGED = "host-identity-changed"
    const val PROTOCOL_MISMATCH = "protocol-mismatch"
    const val SESSION_EXPIRED = "session-expired"
    const val SUBSCRIPTION_REJECTED = "subscription-rejected"
    const val HOST_STOPPED = "host-stopped"
    const val REPLACED = "replaced"
    const val HOST_ERROR = "host-error"
    const val NETWORK_LOST = "network-lost"
    const val INPUT_FAILED = "input-failed"
    /** Phone-side: the grant / input permissions say gamepad input is off on this host. */
    const val GAMEPAD_INPUT_OFF = "gamepad-input-off"
    const val UNKNOWN = "unknown"

    /** Failures the phone itself observes. */
    val client: List<StreamFailureCopy> = listOf(
        StreamFailureCopy(TIMEOUT, HomeUiText::streamFailTimeoutTitle,
            HomeUiText::streamFailTimeoutBody,
            listOf(HomeUiText::streamFailTimeoutStep1, HomeUiText::streamFailTimeoutStep2, HomeUiText::streamFailCheckHostTray), true),
        StreamFailureCopy(NOT_PAIRED, HomeUiText::streamFailNotPairedTitle,
            HomeUiText::streamFailNotPairedBody,
            listOf(HomeUiText::streamFailNotPairedStep1, HomeUiText::streamFailNotPairedStep2), true),
        StreamFailureCopy(TRUST_REVOKED, HomeUiText::streamFailTrustRevokedTitle,
            HomeUiText::streamFailTrustRevokedBody,
            listOf(HomeUiText::streamFailTrustRevokedStep1, HomeUiText::streamFailTrustRevokedStep2), true),
        StreamFailureCopy(HOST_IDENTITY_CHANGED, HomeUiText::streamFailHostIdentityChangedTitle,
            HomeUiText::streamFailHostIdentityChangedBody,
            listOf(HomeUiText::streamFailHostIdentityChangedStep1, HomeUiText::streamFailHostIdentityChangedStep2), true),
        StreamFailureCopy(PROTOCOL_MISMATCH, HomeUiText::streamFailProtocolMismatchTitle,
            HomeUiText::streamFailProtocolMismatchBody,
            listOf(HomeUiText::streamFailProtocolMismatchStep1, HomeUiText::streamFailProtocolMismatchStep2), true),
        StreamFailureCopy(SESSION_EXPIRED, HomeUiText::streamFailSessionExpiredTitle,
            HomeUiText::streamFailSessionExpiredBody,
            listOf(HomeUiText::streamFailSessionExpiredStep1), true),
        StreamFailureCopy(SUBSCRIPTION_REJECTED, HomeUiText::streamFailSubscriptionRejectedTitle,
            HomeUiText::streamFailSubscriptionRejectedBody,
            listOf(HomeUiText::streamFailSubscriptionRejectedStep1, HomeUiText::streamFailSubscriptionRejectedStep2), true),
        StreamFailureCopy(HOST_STOPPED, HomeUiText::streamFailHostStoppedTitle,
            HomeUiText::streamFailHostStoppedBody,
            listOf(HomeUiText::streamFailHostStoppedStep1, HomeUiText::streamFailHostStoppedStep2), true),
        StreamFailureCopy(REPLACED, HomeUiText::streamFailReplacedTitle,
            HomeUiText::streamFailReplacedBody,
            listOf(HomeUiText::streamFailReplacedStep1), true),
        StreamFailureCopy(HOST_ERROR, HomeUiText::streamFailHostErrorTitle,
            HomeUiText::streamFailHostErrorBody,
            listOf(HomeUiText::streamFailHostErrorStep1, HomeUiText::streamFailHostErrorStep2), true),
        StreamFailureCopy(NETWORK_LOST, HomeUiText::streamFailNetworkLostTitle,
            HomeUiText::streamFailNetworkLostBody,
            listOf(HomeUiText::streamFailNetworkLostStep1, HomeUiText::streamFailNetworkLostStep2), true),
        StreamFailureCopy(INPUT_FAILED, HomeUiText::streamFailInputFailedTitle,
            HomeUiText::streamFailInputFailedBody,
            listOf(HomeUiText::streamFailInputFailedStep1), true),
        StreamFailureCopy(GAMEPAD_INPUT_OFF, HomeUiText::streamFailGamepadInputOffTitle,
            HomeUiText::streamFailGamepadInputOffBody,
            listOf(HomeUiText::streamFailGamepadInputOffStep1, HomeUiText::streamFailGamepadInputOffStep2),
            true, warning = true),
        StreamFailureCopy(UNKNOWN, HomeUiText::streamFailUnknownTitle,
            HomeUiText::streamFailUnknownBody,
            listOf(HomeUiText::streamFailUnknownStep1, HomeUiText::streamFailUnknownStep2), true),
    )

    /** `HostErrorCode` values: shown on the PC; the phone only sees [StreamFailureCopy.phoneSees]. */
    val host: List<StreamFailureCopy> = listOf(
        StreamFailureCopy("port-in-use", HomeUiText::streamFailPortInUseTitle,
            HomeUiText::streamFailPortInUseBody,
            listOf(HomeUiText::streamFailPortInUseStep1, HomeUiText::streamFailPortInUseStep2), false, TIMEOUT),
        StreamFailureCopy("port-unavailable", HomeUiText::streamFailPortUnavailableTitle,
            HomeUiText::streamFailPortUnavailableBody,
            listOf(HomeUiText::streamFailPortUnavailableStep1, HomeUiText::streamFailPortUnavailableStep2), false, TIMEOUT),
        StreamFailureCopy("state-locked", HomeUiText::streamFailStateLockedTitle,
            HomeUiText::streamFailStateLockedBody,
            listOf(HomeUiText::streamFailStateLockedStep1), false, TIMEOUT),
        StreamFailureCopy("state-directory-unavailable", HomeUiText::streamFailStateDirectoryUnavailableTitle,
            HomeUiText::streamFailStateDirectoryUnavailableBody,
            listOf(HomeUiText::streamFailStateDirectoryUnavailableStep1, HomeUiText::streamFailStateDirectoryUnavailableStep2), false, TIMEOUT),
        StreamFailureCopy("identity-unreadable", HomeUiText::streamFailIdentityUnreadableTitle,
            HomeUiText::streamFailIdentityUnreadableBody,
            listOf(HomeUiText::streamFailIdentityUnreadableStep1, HomeUiText::streamFailIdentityUnreadableStep2), false, TIMEOUT),
        StreamFailureCopy("trust-state-unreadable", HomeUiText::streamFailTrustStateUnreadableTitle,
            HomeUiText::streamFailTrustStateUnreadableBody,
            listOf(HomeUiText::streamFailTrustStateUnreadableStep1, HomeUiText::streamFailTrustStateUnreadableStep2), false, TIMEOUT),
        StreamFailureCopy("capture-unavailable", HomeUiText::streamFailCaptureUnavailableTitle,
            HomeUiText::streamFailCaptureUnavailableBody,
            listOf(HomeUiText::streamFailCaptureUnavailableStep1, HomeUiText::streamFailCaptureUnavailableStep2), false, TIMEOUT),
        StreamFailureCopy("input-log-unavailable", HomeUiText::streamFailInputLogUnavailableTitle,
            HomeUiText::streamFailInputLogUnavailableBody,
            listOf(HomeUiText::streamFailInputLogUnavailableStep1), false, TIMEOUT),
        StreamFailureCopy("encoder-fallback", HomeUiText::streamFailEncoderFallbackTitle,
            HomeUiText::streamFailEncoderFallbackBody,
            listOf(HomeUiText::streamFailEncoderFallbackStep1), false, null, warning = true),
        StreamFailureCopy("gamepad-driver-missing", HomeUiText::streamFailGamepadDriverMissingTitle,
            HomeUiText::streamFailGamepadDriverMissingBody,
            listOf(HomeUiText::streamFailGamepadDriverMissingStep1), false, GAMEPAD_INPUT_OFF, warning = true),
        StreamFailureCopy("gamepad-unavailable", HomeUiText::streamFailGamepadUnavailableTitle,
            HomeUiText::streamFailGamepadUnavailableBody,
            listOf(HomeUiText::streamFailGamepadUnavailableStep1), false, GAMEPAD_INPUT_OFF, warning = true),
        StreamFailureCopy("startup-failed", HomeUiText::streamFailStartupFailedTitle,
            HomeUiText::streamFailStartupFailedBody,
            listOf(HomeUiText::streamFailStartupFailedStep1, HomeUiText::streamFailStartupFailedStep2), false, TIMEOUT),
    )

    private val byCode: Map<String, StreamFailureCopy> = (client + host).associateBy { it.code }

    /** Card for a native failure code ([StreamHudNative.lastFailure]): a client code, or a host
     *  code a failed host reported; an empty or unknown code falls back to [UNKNOWN]. */
    fun forClient(code: String?): StreamFailureCopy =
        code?.let(byCode::get) ?: requireNotNull(byCode[UNKNOWN])

    /** Card for any known code, client or host; `null` when unknown. */
    fun forCode(code: String?): StreamFailureCopy? = code?.let(byCode::get)

    /** Multi-line card text: title, body, numbered next steps. */
    fun cardText(copy: StreamFailureCopy): String = buildString {
        append(copy.title).append('\n').append(copy.body)
        copy.nextSteps.forEachIndexed { index, step -> append('\n').append(index + 1).append(". ").append(step) }
    }
}
