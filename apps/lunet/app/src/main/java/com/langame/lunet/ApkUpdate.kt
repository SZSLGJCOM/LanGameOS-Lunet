package com.langame.lunet

import android.app.Activity
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.ApplicationInfo
import android.content.pm.PackageInfo
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.os.Build
import android.widget.Toast
import java.io.File
import java.security.MessageDigest
import java.util.zip.ZipFile

internal object ApkUpdate {
    private const val STATUS = "com.langame.lunet.UPDATE_RESULT"

    private fun PackageInfo.signers() = signingInfo?.apkContentsSigners?.map {
        UpdateProtocol.sha(it.toByteArray())
    }?.toSet().orEmpty()

    @Suppress("DEPRECATION")
    fun validate(context: Context, file: File, apk: AppRelease) {
        val pm = context.packageManager
        val installed = pm.getPackageInfo(context.packageName, PackageManager.GET_SIGNING_CERTIFICATES)
        val candidate = checkNotNull(pm.getPackageArchiveInfo(file.absolutePath, PackageManager.GET_SIGNING_CERTIFICATES)) {
            uiText(R.string.update_apk_unreadable)
        }
        check(candidate.packageName == installed.packageName && candidate.longVersionCode == apk.code &&
            candidate.versionName == apk.version && apk.code > installed.longVersionCode) { uiText(R.string.update_apk_mismatch) }
        check(candidate.signers().isNotEmpty() && candidate.signers() == installed.signers()) {
            uiText(R.string.update_apk_signature)
        }
        val info = checkNotNull(candidate.applicationInfo)
        check(info.flags and ApplicationInfo.FLAG_DEBUGGABLE == 0 && info.minSdkVersion <= Build.VERSION.SDK_INT) {
            uiText(R.string.update_apk_unsupported)
        }
        ZipFile(file).use {
            check(it.getEntry("lib/" + ComponentManager.abi(context) + "/liblunet_core.so") != null) {
                uiText(R.string.update_apk_abi)
            }
        }
    }

    /** Stage and rehash the exact bytes written to the OS. The UI must still approve committing the session. */
    fun stage(context: Context, file: File, apk: AppRelease, cancelled: () -> Boolean): Int {
        val installer = context.packageManager.packageInstaller
        val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL).apply {
            setAppPackageName(context.packageName)
            setSize(apk.file.size)
            if (Build.VERSION.SDK_INT >= 31) setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_REQUIRED)
        }
        val id = installer.createSession(params)
        var done = false
        try {
            installer.openSession(id).use { session ->
                val digest = MessageDigest.getInstance("SHA-256")
                session.openWrite("base.apk", 0, apk.file.size).use { output ->
                    file.inputStream().use { input ->
                        val buffer = ByteArray(128 * 1024)
                        while (true) {
                            if (cancelled()) throw DownloadCancelled()
                            val n = input.read(buffer)
                            if (n == -1) break
                            digest.update(buffer, 0, n)
                            output.write(buffer, 0, n)
                        }
                    }
                    session.fsync(output)
                }
                check(digest.digest().toHexString() == apk.file.sha256) { uiText(R.string.update_apk_changed) }
            }
            done = true
            return id
        } finally {
            if (!done) installer.abandonSession(id)
        }
    }

    fun commit(activity: Activity, id: Int) {
        val installer = activity.packageManager.packageInstaller
        val callback = Intent(activity, InstallResultReceiver::class.java).setAction(STATUS)
        // PackageInstaller fills the status and (when needed) the OS confirmation Intent.
        val mutable = if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0
        val pending = PendingIntent.getBroadcast(activity, id, callback, PendingIntent.FLAG_UPDATE_CURRENT or mutable)
        installer.openSession(id).use { it.commit(pending.intentSender) }
    }

    @Suppress("DEPRECATION")
    fun result(context: Context, intent: Intent) {
        if (intent.action != STATUS) return
        val message = when (intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)) {
            PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                val next = intent.getParcelableExtra<Intent>(Intent.EXTRA_INTENT)
                if (next != null && LinuxSessionService.currentHandle() == 0L) {
                    try {
                        context.startActivity(next.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                        return
                    } catch (_: android.content.ActivityNotFoundException) {
                        // Some managed devices do not expose an installer.
                    } catch (_: SecurityException) {
                        // Device policy may disallow sideloading.
                    }
                }
                uiText(R.string.update_apk_prompt_failed)
            }
            PackageInstaller.STATUS_SUCCESS -> uiText(R.string.update_apk_updated)
            PackageInstaller.STATUS_FAILURE_ABORTED -> uiText(R.string.update_apk_cancelled)
            PackageInstaller.STATUS_FAILURE_STORAGE -> uiText(R.string.update_apk_no_space)
            PackageInstaller.STATUS_FAILURE_BLOCKED -> uiText(R.string.update_apk_blocked)
            else -> uiText(R.string.update_apk_failed)
        }
        Toast.makeText(context, message, Toast.LENGTH_LONG).show()
    }
}

/** Only the explicit pending intent held by the system can deliver the result. */
class InstallResultReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) = ApkUpdate.result(context, intent)
}
