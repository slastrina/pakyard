package com.iokig.pakyard.apk

import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.core.content.FileProvider
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File
import java.util.concurrent.TimeUnit
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.Constraints
import androidx.work.NetworkType
import org.json.JSONObject

@InvokeArg
class PathArgs {
    lateinit var path: String
}

@InvokeArg
class PackageArgs {
    lateinit var packageName: String
}

@InvokeArg
class ScheduleArgs {
    var watchFile: String = ""
    var hours: Long = 6
    var enabled: Boolean = true
}

@InvokeArg
class BoardArgs {
    var json: String = "{}"
}

@TauriPlugin
class ApkPlugin(private val activity: Activity) : Plugin(activity) {
    private val second = SecondScreen(activity)

    /** Turn the background check on (or off) and point it at Pakyard's watch list. */
    @Command
    fun scheduleChecks(invoke: Invoke) {
        val args = invoke.parseArgs(ScheduleArgs::class.java)
        val wm = WorkManager.getInstance(activity.applicationContext)
        activity.getSharedPreferences(UpdateWorker.PREFS, android.content.Context.MODE_PRIVATE)
            .edit().putString("watchFile", args.watchFile).apply()
        if (!args.enabled || args.hours <= 0) {
            wm.cancelUniqueWork(UpdateWorker.WORK)
        } else {
            val req = PeriodicWorkRequestBuilder<UpdateWorker>(maxOf(args.hours, 1), TimeUnit.HOURS)
                .setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build())
                .build()
            wm.enqueueUniquePeriodicWork(UpdateWorker.WORK, ExistingPeriodicWorkPolicy.UPDATE, req)
        }
        invoke.resolve()
    }

    /** Show (or refresh) the update list on a second display. Resolves { shown }. */
    @Command
    fun showSecondary(invoke: Invoke) {
        val args = invoke.parseArgs(BoardArgs::class.java)
        activity.runOnUiThread {
            val ret = JSObject()
            try {
                ret.put("shown", second.show(JSONObject(args.json)))
            } catch (e: Exception) {
                ret.put("shown", false)
            }
            invoke.resolve(ret)
        }
    }

    @Command
    fun hideSecondary(invoke: Invoke) {
        activity.runOnUiThread {
            second.hide()
            invoke.resolve()
        }
    }

    /** Android's own system update screen (falls back to "About phone"). */
    @Command
    fun openSystemUpdates(invoke: Invoke) {
        val tries = listOf(
            Intent("android.settings.SYSTEM_UPDATE_SETTINGS"),
            Intent(Settings.ACTION_DEVICE_INFO_SETTINGS),
            Intent(Settings.ACTION_SETTINGS),
        )
        for (i in tries) {
            try {
                activity.startActivity(i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                invoke.resolve()
                return
            } catch (e: Exception) {
            }
        }
        invoke.reject("No settings screen to open")
    }

    @Command
    fun install(invoke: Invoke) {
        val args = invoke.parseArgs(PathArgs::class.java)
        val file = File(args.path)
        if (!file.exists()) {
            invoke.reject("The downloaded APK is missing: ${args.path}")
            return
        }
        val pm = activity.packageManager
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && !pm.canRequestPackageInstalls()) {
            val settings = Intent(
                Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                Uri.parse("package:${activity.packageName}")
            )
            activity.startActivity(settings)
            invoke.reject("Allow Pakyard to install apps in the screen that just opened, then tap Install again.")
            return
        }
        val archive = pm.getPackageArchiveInfo(file.path, 0)
        val uri = FileProvider.getUriForFile(activity, "${activity.packageName}.apkprovider", file)
        val intent = Intent(Intent.ACTION_VIEW)
            .setDataAndType(uri, "application/vnd.android.package-archive")
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
        activity.startActivity(intent)
        val ret = JSObject()
        ret.put("packageName", archive?.packageName)
        ret.put("versionName", archive?.versionName)
        invoke.resolve(ret)
    }

    @Command
    fun uninstall(invoke: Invoke) {
        val args = invoke.parseArgs(PackageArgs::class.java)
        val intent = Intent(Intent.ACTION_DELETE, Uri.parse("package:${args.packageName}")).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        activity.startActivity(intent)
        invoke.resolve()
    }

    @Command
    fun canInstall(invoke: Invoke) {
        val ok = Build.VERSION.SDK_INT < Build.VERSION_CODES.O || activity.packageManager.canRequestPackageInstalls()
        val ret = JSObject()
        ret.put("value", ok)
        invoke.resolve(ret)
    }

    @Command
    fun allowInstalls(invoke: Invoke) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && !activity.packageManager.canRequestPackageInstalls()) {
            activity.startActivity(
                Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:${activity.packageName}"))
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            )
        }
        invoke.resolve()
    }

    @Command
    fun launch(invoke: Invoke) {
        val args = invoke.parseArgs(PackageArgs::class.java)
        val intent = activity.packageManager.getLaunchIntentForPackage(args.packageName)
        if (intent == null) {
            invoke.reject("${args.packageName} isn't installed, or has nothing to open")
            return
        }
        activity.startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        invoke.resolve()
    }

    @Command
    fun archiveInfo(invoke: Invoke) {
        val args = invoke.parseArgs(PathArgs::class.java)
        val archive = activity.packageManager.getPackageArchiveInfo(args.path, 0)
        val ret = JSObject()
        ret.put("packageName", archive?.packageName)
        ret.put("versionName", archive?.versionName)
        ret.put("installed", false)
        invoke.resolve(ret)
    }

    @Command
    fun packageInfo(invoke: Invoke) {
        val args = invoke.parseArgs(PackageArgs::class.java)
        val ret = JSObject()
        ret.put("packageName", args.packageName)
        try {
            val info = activity.packageManager.getPackageInfo(args.packageName, 0)
            ret.put("versionName", info.versionName)
            ret.put("installed", true)
        } catch (e: PackageManager.NameNotFoundException) {
            ret.put("installed", false)
        }
        invoke.resolve(ret)
    }
}
