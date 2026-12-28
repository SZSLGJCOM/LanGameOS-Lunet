package com.langame.lunet

import android.app.Activity
import java.io.File

internal object EpicVerifySheet {
    fun show(activity: Activity, directory: File, manage: () -> Unit) {
        val context = activity.applicationContext
        EpicTaskSheet.run(activity, uiText(R.string.epic_verify), uiText(R.string.epic_verify_scope), uiText(R.string.epic_cancel_check),
            task = { active, update ->
                RuntimeDataLease.acquire(context.filesDir).use {
                    EpicVerify.check(directory, active) { done, total -> update(uiText(R.string.epic_verify_progress, done, total)) }
                }
            }) { result ->
            LunetSheet(activity, uiText(R.string.epic_results)).text(describe(result))
                .text(uiText(R.string.epic_repair_scope))
                .action(uiText(R.string.epic_manage), action = manage)
                .show()
        }
    }

    fun describe(result: EpicVerifyResult): String = when (result.issue) {
        EpicVerifyIssue.NO_MANIFEST -> uiText(R.string.epic_manifest_missing)
        EpicVerifyIssue.AMBIGUOUS -> uiText(R.string.epic_manifest_ambiguous)
        EpicVerifyIssue.UNSUPPORTED -> uiText(R.string.epic_manifest_unsupported)
        EpicVerifyIssue.INVALID -> uiText(R.string.epic_manifest_invalid)
        EpicVerifyIssue.UNREADABLE -> uiText(R.string.epic_manifest_unreadable)
        EpicVerifyIssue.CANCELLED -> uiText(R.string.epic_verify_canceled)
        null -> buildString {
            append(when {
                result.missing + result.damaged > 0 -> uiText(R.string.epic_repair_needed)
                result.checked == 0 -> uiText(R.string.epic_no_files)
                result.optional > 0 -> uiText(R.string.epic_verified_files)
                else -> uiText(R.string.epic_verified)
            })
            append(uiText(R.string.epic_verify_counts, result.checked, result.damaged, result.missing))
            if (result.optional > 0) append(uiQuantity(R.plurals.epic_optional_count, result.optional, result.optional))
        }
    }
}
