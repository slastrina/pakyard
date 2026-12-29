package com.iokig.pakyard.apk

import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.core.content.FileProvider
import androidx.activity.result.ActivityResult
import app.tauri.annotation.ActivityCallback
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
    var notify: Boolean = true
}

@InvokeArg
class WaitingArgs {
    var ids: List<String> = emptyList()
}

@InvokeArg
class LimitedArgs {
    var host: String = ""
    var count: Int = 0
    var hasToken: Boolean = false
}

@InvokeArg
class BoardArgs {
    var json: String = "{}"
}

@TauriPlugin
class ApkPlugin(private val activity: Activity) : Plugin(activity) {
    private val second = SecondScreen(activity)

    // A file opened with Pakyard ("Open with") or shared to it: kept until the page asks.
    private var shared: JSObject? = null
    // The page the widget or a notification asked for, until the page asks.
    private var page: String? = null
    private var visible = true

    override fun onResume() { visible = true }
    override fun onPause() { visible = false }

    override fun load(webView: android.webkit.WebView) {
        catchShared(activity.intent)
    }

    override fun onNewIntent(intent: Intent) {
        catchShared(intent)
    }

    private fun catchShared(intent: Intent?) {
        if (intent == null) return
        intent.getStringExtra(UpdateWidget.OPEN)?.let {
            page = it
            intent.removeExtra(UpdateWidget.OPEN) // once: not again after a rotation
        }
        val uri: Uri? = when (intent.action) {
            Intent.ACTION_VIEW -> intent.data
            Intent.ACTION_SEND -> if (Build.VERSION.SDK_INT >= 33) intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
                else @Suppress("DEPRECATION") (intent.getParcelableExtra(Intent.EXTRA_STREAM) as? Uri)
            else -> null
        }
        val text = when {
            uri != null -> try { readText(uri) } catch (e: Exception) { null }
            intent.action == Intent.ACTION_SEND -> intent.getStringExtra(Intent.EXTRA_TEXT)
            else -> null
        } ?: return
        val got = JSObject()
        got.put("text", text)
        got.put("name", uri?.let { nameOf(it) })
        shared = got
        // Handled: a rotation or a restart mustn't import it again.
        activity.intent = Intent(activity, activity.javaClass)
    }

    private fun readText(uri: Uri): String {
        val stream = activity.contentResolver.openInputStream(uri) ?: throw Exception("Couldn't open it")
        stream.use {
            val bytes = it.readBytes()
            if (bytes.size > 16 * 1024 * 1024) throw Exception("That file is too big to be an app list")
            return String(bytes, Charsets.UTF_8)
        }
    }

    private fun nameOf(uri: Uri): String? {
        if (uri.scheme == "file") return uri.lastPathSegment
        return try {
            activity.contentResolver.query(uri, arrayOf(android.provider.OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
                if (c.moveToFirst()) c.getString(0) else null
            }
        } catch (e: Exception) { null }
    }

    @Command
    fun takeShared(invoke: Invoke) {
        val got = shared ?: JSObject()
        shared = null
        got.put("open", page)
        page = null
        invoke.resolve(got)
    }

    /** What the home screen widget counts: the apps with an update waiting. */
    @Command
    fun setWaiting(invoke: Invoke) {
        val args = invoke.parseArgs(WaitingArgs::class.java)
        UpdateWidget.save(activity.applicationContext, args.ids.toSet())
        invoke.resolve()
    }

    /** A scheduled check hit a host's limit. On screen, the page says so itself. */
    @Command
    fun notifyLimited(invoke: Invoke) {
        val args = invoke.parseArgs(LimitedArgs::class.java)
        if (!visible) UpdateWorker.notifyLimited(activity.applicationContext, args.host, args.count, args.hasToken)
        invoke.resolve()
    }

    /** Asks the launcher to add the widget. Resolves { value }: whether it can. */
    @Command
    fun addWidget(invoke: Invoke) {
        val manager = android.appwidget.AppWidgetManager.getInstance(activity)
        val ok = Build.VERSION.SDK_INT >= 26 && manager.isRequestPinAppWidgetSupported &&
            manager.requestPinAppWidget(android.content.ComponentName(activity, UpdateWidget::class.java), null, null)
        val ret = JSObject()
        ret.put("value", ok)
        invoke.resolve(ret)
    }

    // A file the system's picker chose comes as a content:// link, which only Android can read.
    @Command
    fun readUri(invoke: Invoke) {
        val args = invoke.parseArgs(PathArgs::class.java)
        try {
            val ret = JSObject()
            ret.put("text", readText(Uri.parse(args.path)))
            invoke.resolve(ret)
        } catch (e: Exception) {
            invoke.reject(e.message ?: "Couldn't read that file")
        }
    }

    /** Turn the background check on (or off) and point it at Pakyard's watch list. */
    @Command
    fun scheduleChecks(invoke: Invoke) {
        val args = invoke.parseArgs(ScheduleArgs::class.java)
        val wm = WorkManager.getInstance(activity.applicationContext)
        activity.getSharedPreferences(UpdateWorker.PREFS, android.content.Context.MODE_PRIVATE)
            .edit().putString("watchFile", args.watchFile).putBoolean("notify", args.notify).apply()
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
        // Android refuses an update signed by someone else with little more than "App not
        // installed": say so first, and what can be done.
        archive?.packageName?.let { name ->
            if (signedByOthers(name, file.path)) {
                val label = try { pm.getApplicationLabel(pm.getApplicationInfo(name, 0)) } catch (e: Exception) { name }
                invoke.reject("The $label on this phone was signed by someone else (it came from a different store), so Android won't update it with this one. Keep updating it where it came from, or uninstall it first: that deletes its data.")
                return
            }
        }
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

    /** Uninstalls and answers once Android's own question is answered, whichever way. */
    @Command
    fun uninstallWait(invoke: Invoke) {
        val args = invoke.parseArgs(PackageArgs::class.java)
        @Suppress("DEPRECATION")
        val intent = Intent(Intent.ACTION_UNINSTALL_PACKAGE, Uri.parse("package:${args.packageName}"))
            .putExtra(Intent.EXTRA_RETURN_RESULT, true)
        startActivityForResult(invoke, intent, "uninstallDone")
    }

    @ActivityCallback
    fun uninstallDone(invoke: Invoke, @Suppress("UNUSED_PARAMETER") result: ActivityResult) {
        // The package list says what happened; the result code differs between makers.
        packageInfo(invoke)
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

    private fun codeOf(info: android.content.pm.PackageInfo?): Long = when {
        info == null -> 0
        Build.VERSION.SDK_INT >= 28 -> info.longVersionCode
        else -> @Suppress("DEPRECATION") info.versionCode.toLong()
    }

    /** Is the installed `name` signed with none of the keys that signed the APK at `path`? */
    private fun signedByOthers(name: String, path: String): Boolean {
        if (Build.VERSION.SDK_INT < 28) return false
        val flag = PackageManager.GET_SIGNING_CERTIFICATES
        val pm = activity.packageManager
        fun keys(info: android.content.pm.PackageInfo?): Set<String> {
            val s = info?.signingInfo ?: return emptySet()
            val now = s.apkContentsSigners?.toList().orEmpty()
            // A developer may have changed keys: the older ones count too.
            val before = if (s.hasMultipleSigners()) emptyList() else s.signingCertificateHistory?.toList().orEmpty()
            return (now + before).map { it.toCharsString() }.toSet()
        }
        val mine = keys(try { pm.getPackageInfo(name, flag) } catch (e: PackageManager.NameNotFoundException) { null })
        val theirs = keys(pm.getPackageArchiveInfo(path, flag))
        // Unreadable either way: let Android decide.
        return mine.isNotEmpty() && theirs.isNotEmpty() && mine.intersect(theirs).isEmpty()
    }

    /** The apps people installed, with the store each came from. System apps only once updated. */
    @Command
    fun installedApps(invoke: Invoke) {
        val pm = activity.packageManager
        Thread {
            val list = org.json.JSONArray()
            for (info in pm.getInstalledPackages(0)) {
                val app = info.applicationInfo ?: continue
                val system = app.flags and android.content.pm.ApplicationInfo.FLAG_SYSTEM != 0
                val updated = app.flags and android.content.pm.ApplicationInfo.FLAG_UPDATED_SYSTEM_APP != 0
                if (system && !updated) continue
                val installer = try {
                    if (Build.VERSION.SDK_INT >= 30) {
                        val s = pm.getInstallSourceInfo(info.packageName)
                        s.installingPackageName ?: s.initiatingPackageName
                    } else @Suppress("DEPRECATION") pm.getInstallerPackageName(info.packageName)
                } catch (e: Exception) { null }
                val code = codeOf(info)
                list.put(JSONObject().put("packageName", info.packageName).put("label", app.loadLabel(pm).toString())
                    .put("versionName", info.versionName ?: "").put("versionCode", code).put("installer", installer ?: ""))
            }
            val ret = JSObject()
            ret.put("apps", list)
            invoke.resolve(ret)
        }.start()
    }

    /** Google Play's own list of updates (no other app may see or install those), or one app's page. */
    @Command
    fun openPlay(invoke: Invoke) {
        val name = invoke.parseArgs(PackageArgs::class.java).packageName
        val tries = if (name.isNotEmpty()) listOf(
            Intent(Intent.ACTION_VIEW, Uri.parse("market://details?id=$name")).setPackage("com.android.vending"),
            Intent(Intent.ACTION_VIEW, Uri.parse("https://play.google.com/store/apps/details?id=$name"))
        ) else listOfNotNull(
            Intent("com.google.android.finsky.VIEW_MY_DOWNLOADS").setPackage("com.android.vending"),
            activity.packageManager.getLaunchIntentForPackage("com.android.vending")
        )
        for (i in tries) {
            try {
                activity.startActivity(i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                invoke.resolve()
                return
            } catch (e: Exception) {
                // The next way.
            }
        }
        invoke.reject("Google Play isn't on this device")
    }

    @Command
    fun archiveInfo(invoke: Invoke) {
        val args = invoke.parseArgs(PathArgs::class.java)
        val archive = activity.packageManager.getPackageArchiveInfo(args.path, 0)
        val ret = JSObject()
        ret.put("packageName", archive?.packageName)
        ret.put("versionName", archive?.versionName)
        ret.put("versionCode", codeOf(archive))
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
            ret.put("versionCode", codeOf(info))
            ret.put("installed", true)
        } catch (e: PackageManager.NameNotFoundException) {
            ret.put("installed", false)
        }
        invoke.resolve(ret)
    }
}
