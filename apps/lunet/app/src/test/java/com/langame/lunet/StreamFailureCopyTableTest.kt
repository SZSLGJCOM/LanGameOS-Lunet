package com.langame.lunet

import org.junit.Assert.assertEquals
import org.junit.Test

/**
 * The streaming failure cards read like [HomeUiText]: every
 * card's title, body and next steps are the `streamFail…` entries, field by field.
 */
class StreamFailureCopyTableTest {
    private fun card(code: String) = requireNotNull(StreamFailureText.forCode(code)) { code }

    @Test
    fun everyCardUsesTheCopyTable() {
        card("timeout").let {
            assertEquals(HomeUiText.streamFailTimeoutTitle, it.title)
            assertEquals(HomeUiText.streamFailTimeoutBody, it.body)
            assertEquals(listOf(HomeUiText.streamFailTimeoutStep1, HomeUiText.streamFailTimeoutStep2, HomeUiText.streamFailCheckHostTray), it.nextSteps)
        }
        card("not-paired").let {
            assertEquals(HomeUiText.streamFailNotPairedTitle, it.title)
            assertEquals(HomeUiText.streamFailNotPairedBody, it.body)
            assertEquals(listOf(HomeUiText.streamFailNotPairedStep1, HomeUiText.streamFailNotPairedStep2), it.nextSteps)
        }
        card("trust-revoked").let {
            assertEquals(HomeUiText.streamFailTrustRevokedTitle, it.title)
            assertEquals(HomeUiText.streamFailTrustRevokedBody, it.body)
            assertEquals(listOf(HomeUiText.streamFailTrustRevokedStep1, HomeUiText.streamFailTrustRevokedStep2), it.nextSteps)
        }
        card("host-identity-changed").let {
            assertEquals(HomeUiText.streamFailHostIdentityChangedTitle, it.title)
            assertEquals(HomeUiText.streamFailHostIdentityChangedBody, it.body)
            assertEquals(listOf(HomeUiText.streamFailHostIdentityChangedStep1, HomeUiText.streamFailHostIdentityChangedStep2), it.nextSteps)
        }
        card("protocol-mismatch").let {
            assertEquals(HomeUiText.streamFailProtocolMismatchTitle, it.title)
            assertEquals(HomeUiText.streamFailProtocolMismatchBody, it.body)
            assertEquals(listOf(HomeUiText.streamFailProtocolMismatchStep1, HomeUiText.streamFailProtocolMismatchStep2), it.nextSteps)
        }
        card("session-expired").let {
            assertEquals(HomeUiText.streamFailSessionExpiredTitle, it.title)
            assertEquals(HomeUiText.streamFailSessionExpiredBody, it.body)
            assertEquals(listOf(HomeUiText.streamFailSessionExpiredStep1), it.nextSteps)
        }
        card("subscription-rejected").let {
            assertEquals(HomeUiText.streamFailSubscriptionRejectedTitle, it.title)
            assertEquals(HomeUiText.streamFailSubscriptionRejectedBody, it.body)
            assertEquals(listOf(HomeUiText.streamFailSubscriptionRejectedStep1, HomeUiText.streamFailSubscriptionRejectedStep2), it.nextSteps)
        }
        card("host-stopped").let {
            assertEquals(HomeUiText.streamFailHostStoppedTitle, it.title)
            assertEquals(HomeUiText.streamFailHostStoppedBody, it.body)
            assertEquals(listOf(HomeUiText.streamFailHostStoppedStep1, HomeUiText.streamFailHostStoppedStep2), it.nextSteps)
        }
        card("replaced").let {
            assertEquals(HomeUiText.streamFailReplacedTitle, it.title)
            assertEquals(HomeUiText.streamFailReplacedBody, it.body)
            assertEquals(listOf(HomeUiText.streamFailReplacedStep1), it.nextSteps)
        }
        card("host-error").let {
            assertEquals(HomeUiText.streamFailHostErrorTitle, it.title)
            assertEquals(HomeUiText.streamFailHostErrorBody, it.body)
            assertEquals(listOf(HomeUiText.streamFailHostErrorStep1, HomeUiText.streamFailHostErrorStep2), it.nextSteps)
        }
        card("network-lost").let {
            assertEquals(HomeUiText.streamFailNetworkLostTitle, it.title)
            assertEquals(HomeUiText.streamFailNetworkLostBody, it.body)
            assertEquals(listOf(HomeUiText.streamFailNetworkLostStep1, HomeUiText.streamFailNetworkLostStep2), it.nextSteps)
        }
        card("input-failed").let {
            assertEquals(HomeUiText.streamFailInputFailedTitle, it.title)
            assertEquals(HomeUiText.streamFailInputFailedBody, it.body)
            assertEquals(listOf(HomeUiText.streamFailInputFailedStep1), it.nextSteps)
        }
        card("gamepad-input-off").let {
            assertEquals(HomeUiText.streamFailGamepadInputOffTitle, it.title)
            assertEquals(HomeUiText.streamFailGamepadInputOffBody, it.body)
            assertEquals(listOf(HomeUiText.streamFailGamepadInputOffStep1, HomeUiText.streamFailGamepadInputOffStep2), it.nextSteps)
        }
        card("unknown").let {
            assertEquals(HomeUiText.streamFailUnknownTitle, it.title)
            assertEquals(HomeUiText.streamFailUnknownBody, it.body)
            assertEquals(listOf(HomeUiText.streamFailUnknownStep1, HomeUiText.streamFailUnknownStep2), it.nextSteps)
        }
        card("port-in-use").let {
            assertEquals(HomeUiText.streamFailPortInUseTitle, it.title)
            assertEquals(HomeUiText.streamFailPortInUseBody, it.body)
            assertEquals(listOf(HomeUiText.streamFailPortInUseStep1, HomeUiText.streamFailPortInUseStep2), it.nextSteps)
        }
        card("port-unavailable").let {
            assertEquals(HomeUiText.streamFailPortUnavailableTitle, it.title)
            assertEquals(HomeUiText.streamFailPortUnavailableBody, it.body)
            assertEquals(listOf(HomeUiText.streamFailPortUnavailableStep1, HomeUiText.streamFailPortUnavailableStep2), it.nextSteps)
        }
        card("state-locked").let {
            assertEquals(HomeUiText.streamFailStateLockedTitle, it.title)
            assertEquals(HomeUiText.streamFailStateLockedBody, it.body)
            assertEquals(listOf(HomeUiText.streamFailStateLockedStep1), it.nextSteps)
        }
        card("state-directory-unavailable").let {
            assertEquals(HomeUiText.streamFailStateDirectoryUnavailableTitle, it.title)
            assertEquals(HomeUiText.streamFailStateDirectoryUnavailableBody, it.body)
            assertEquals(listOf(HomeUiText.streamFailStateDirectoryUnavailableStep1, HomeUiText.streamFailStateDirectoryUnavailableStep2), it.nextSteps)
        }
        card("identity-unreadable").let {
            assertEquals(HomeUiText.streamFailIdentityUnreadableTitle, it.title)
            assertEquals(HomeUiText.streamFailIdentityUnreadableBody, it.body)
            assertEquals(listOf(HomeUiText.streamFailIdentityUnreadableStep1, HomeUiText.streamFailIdentityUnreadableStep2), it.nextSteps)
        }
        card("trust-state-unreadable").let {
            assertEquals(HomeUiText.streamFailTrustStateUnreadableTitle, it.title)
            assertEquals(HomeUiText.streamFailTrustStateUnreadableBody, it.body)
            assertEquals(listOf(HomeUiText.streamFailTrustStateUnreadableStep1, HomeUiText.streamFailTrustStateUnreadableStep2), it.nextSteps)
        }
        card("capture-unavailable").let {
            assertEquals(HomeUiText.streamFailCaptureUnavailableTitle, it.title)
            assertEquals(HomeUiText.streamFailCaptureUnavailableBody, it.body)
            assertEquals(listOf(HomeUiText.streamFailCaptureUnavailableStep1, HomeUiText.streamFailCaptureUnavailableStep2), it.nextSteps)
        }
        card("input-log-unavailable").let {
            assertEquals(HomeUiText.streamFailInputLogUnavailableTitle, it.title)
            assertEquals(HomeUiText.streamFailInputLogUnavailableBody, it.body)
            assertEquals(listOf(HomeUiText.streamFailInputLogUnavailableStep1), it.nextSteps)
        }
        card("encoder-fallback").let {
            assertEquals(HomeUiText.streamFailEncoderFallbackTitle, it.title)
            assertEquals(HomeUiText.streamFailEncoderFallbackBody, it.body)
            assertEquals(listOf(HomeUiText.streamFailEncoderFallbackStep1), it.nextSteps)
        }
        card("gamepad-driver-missing").let {
            assertEquals(HomeUiText.streamFailGamepadDriverMissingTitle, it.title)
            assertEquals(HomeUiText.streamFailGamepadDriverMissingBody, it.body)
            assertEquals(listOf(HomeUiText.streamFailGamepadDriverMissingStep1), it.nextSteps)
        }
        card("gamepad-unavailable").let {
            assertEquals(HomeUiText.streamFailGamepadUnavailableTitle, it.title)
            assertEquals(HomeUiText.streamFailGamepadUnavailableBody, it.body)
            assertEquals(listOf(HomeUiText.streamFailGamepadUnavailableStep1), it.nextSteps)
        }
        card("startup-failed").let {
            assertEquals(HomeUiText.streamFailStartupFailedTitle, it.title)
            assertEquals(HomeUiText.streamFailStartupFailedBody, it.body)
            assertEquals(listOf(HomeUiText.streamFailStartupFailedStep1, HomeUiText.streamFailStartupFailedStep2), it.nextSteps)
        }
        assertEquals(26, (StreamFailureText.client + StreamFailureText.host).size)
    }

    @Test
    fun timeoutEndsWithTheHostTrayHint() {
        assertEquals(HomeUiText.streamFailCheckHostTray, card(StreamFailureText.TIMEOUT).nextSteps.last())
    }
}
