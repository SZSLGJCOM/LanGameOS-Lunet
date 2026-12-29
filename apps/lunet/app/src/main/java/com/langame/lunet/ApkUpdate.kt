package com.langame.lunet

import android.Manifest
import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.content.pm.ApplicationInfo
import android.content.pm.PackageInfo
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.ParcelFileDescriptor
import java.io.File
import java.io.FileNotFoundException
import java.nio.file.Files
import java.util.zip.ZipFile

internal object ApkUpdate {
    const val MIME_TYPE = "application/vnd.android.package-archive"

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

    @Suppress("DEPRECATION")
    fun prompt(activity: Activity, file: File) {
        val pm = activity.packageManager
        check(pm.canRequestPackageInstalls()) { uiText(R.string.update_blocked) }
        val uri = Uri.Builder().scheme("content").authority(activity.packageName + ".updates")
            .appendPath(file.name).build()
        val intent = Intent(Intent.ACTION_VIEW).setDataAndType(uri, MIME_TYPE)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        // Browsers and file managers may also register for APKs. Grant access only to a system installer.
        val flags = PackageManager.MATCH_DEFAULT_ONLY or PackageManager.MATCH_SYSTEM_ONLY
        val installer = pm.queryIntentActivities(intent, flags).firstOrNull {
            pm.checkPermission(Manifest.permission.INSTALL_PACKAGES, it.activityInfo.packageName) ==
                PackageManager.PERMISSION_GRANTED
        }?.activityInfo ?: error(uiText(R.string.update_apk_prompt_failed))
        try {
            activity.startActivity(intent.setClassName(installer.packageName, installer.name))
        } catch (e: ActivityNotFoundException) {
            throw IllegalStateException(uiText(R.string.update_apk_prompt_failed), e)
        } catch (e: SecurityException) {
            throw IllegalStateException(uiText(R.string.update_blocked), e)
        }
    }
}

class UpdateApkProvider : ReadOnlyFileProvider() {
    override fun getType(uri: Uri) = ApkUpdate.MIME_TYPE

    override fun file(uri: Uri): File {
        val app = context ?: throw FileNotFoundException()
        val name = uri.pathSegments.singleOrNull()
        if (uri.authority != app.packageName + ".updates" || name == null || !apkName.matches(name)) {
            throw FileNotFoundException()
        }
        val file = File(app.cacheDir, "updates/$name")
        if (!file.isFile || Files.isSymbolicLink(file.toPath())) throw FileNotFoundException()
        return file
    }

    // The installer can open the URI after a process restart. Verify and hand off the same descriptor.
    override fun openReadOnly(file: File): ParcelFileDescriptor = file.inputStream().use { input ->
        if (UpdateTransfer.sha256(input) != file.nameWithoutExtension) throw FileNotFoundException()
        input.channel.position(0)
        ParcelFileDescriptor.dup(input.fd)
    }

    private val apkName = Regex("[a-f0-9]{64}[.]apk")
}
