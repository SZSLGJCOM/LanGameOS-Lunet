package com.langame.lunet

internal enum class SetupOfferCase(val retry: Boolean, val stream: Boolean) {
    Unsupported(false, true),
    TerminalInstallFailure(true, true),
    RecoverableFailure(true, false);

    companion object {
        fun forInstall(error: Throwable): SetupOfferCase = when (error) {
            is DownloadCancelled, is NotEnoughSpace, is SessionActiveException -> RecoverableFailure
            else -> TerminalInstallFailure
        }
    }
}

/** The setup draft owns dismissal when returning from storage management. */
internal fun LunetSheet.setupSources(
    dismissBeforeAction: Boolean = true,
    fetchDefault: (() -> Unit)?,
    pickLocal: () -> Unit,
) {
    if (fetchDefault != null) {
        action(ComponentSetupText.acquireDefault, description = ComponentSetupText.acquireDefaultDesc,
            dismissBeforeAction = dismissBeforeAction, action = fetchDefault)
    }
    action(
        if (fetchDefault == null) uiText(R.string.setup_pick_again) else ComponentSetupText.pickSetup,
        description = if (fetchDefault == null) "" else ComponentSetupText.pickSetupDesc,
        dismissBeforeAction = dismissBeforeAction, action = pickLocal,
    )
}

internal fun LunetSheet.setupFailureActions(
    case: SetupOfferCase,
    retry: () -> Unit,
    openStream: () -> Unit,
    details: () -> Unit,
) {
    if (case.retry) action(ComponentSetupText.retry, description = ComponentSetupText.retryDesc, action = retry)
    if (case.stream) action(ComponentSetupText.openStream, description = ComponentSetupText.openStreamDesc, action = openStream)
    action(ComponentSetupText.details, description = ComponentSetupText.detailsDesc,
        icon = R.drawable.ic_settings, action = details)
}
