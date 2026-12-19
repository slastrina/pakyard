package com.iokig.pakyard.apk

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.work.Worker
import androidx.work.WorkerParameters
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder

/**
 * Checks the apps Pakyard tracks while Pakyard itself is closed. Pakyard writes the list to
 * watch.json (repo, installed version, package name); this asks each release site for the
 * newest version and posts one notification for anything it hasn't announced before. Nothing
 * goes anywhere but the release sites.
 */
class UpdateWorker(context: Context, params: WorkerParameters) : Worker(context, params) {

    override fun doWork(): Result {
        val prefs = applicationContext.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        val path = prefs.getString("watchFile", null) ?: return Result.success()
        val file = File(path)
        if (!file.exists()) return Result.success()
        val watch = try { JSONObject(file.readText()) } catch (e: Exception) { return Result.success() }
        val apps = watch.optJSONArray("apps") ?: return Result.success()
        val tokens = watch.optJSONObject("tokens") ?: JSONObject()
        val announced = prefs.getStringSet("announced", emptySet())!!.toMutableSet()
        val fresh = mutableListOf<String>()

        for (i in 0 until apps.length()) {
            val app = apps.getJSONObject(i)
            val latest = try { newest(app, tokens) } catch (e: Exception) { null } ?: continue
            var installed = app.optString("installed", "")
            val pkg = app.optString("androidPackage", "")
            if (pkg.isNotEmpty()) {
                try {
                    installed = applicationContext.packageManager.getPackageInfo(pkg, 0).versionName ?: installed
                } catch (e: PackageManager.NameNotFoundException) {
                } catch (e: SecurityException) {
                }
            }
            if (installed.isEmpty() || !isNewer(latest, installed)) continue
            val key = app.optString("id") + "@" + latest
            if (announced.add(key)) fresh.add(app.optString("name") + " " + latest)
        }
        prefs.edit().putStringSet("announced", announced).apply()
        if (fresh.isNotEmpty()) notify(fresh)
        return Result.success()
    }

    /** Tokens go only to the host they belong to, in that host's own header. */
    private fun get(url: String, kind: String, token: String?): String {
        val c = URL(url).openConnection() as HttpURLConnection
        c.connectTimeout = 15000
        c.readTimeout = 20000
        c.setRequestProperty("User-Agent", "Pakyard-Android")
        c.setRequestProperty("Accept", "application/json")
        if (!token.isNullOrEmpty()) {
            when (kind) {
                "github" -> c.setRequestProperty("Authorization", "Bearer $token")
                "gitlab" -> c.setRequestProperty("PRIVATE-TOKEN", token)
                else -> c.setRequestProperty("Authorization", "token $token")
            }
        }
        try {
            if (c.responseCode != 200) throw IllegalStateException("HTTP ${c.responseCode}")
            return c.inputStream.bufferedReader().readText()
        } finally {
            c.disconnect()
        }
    }

    private fun newest(app: JSONObject, tokens: JSONObject): String? {
        val repo = app.getJSONObject("repo")
        val host = repo.getString("host")
        val path = repo.getString("path")
        val kind = repo.getString("kind")
        val token = tokens.optString(if (kind == "github") "github.com" else host, "")
        val pre = app.optBoolean("prereleases", false)
        val body = when (kind) {
            "github" -> get("https://api.github.com/repos/$path/releases?per_page=15", kind, token)
            "gitlab" -> get("https://$host/api/v4/projects/${URLEncoder.encode(path, "UTF-8")}/releases?per_page=15", kind, token)
            else -> get("https://$host/api/v1/repos/$path/releases?limit=15", kind, token)
        }
        val list = JSONArray(body)
        var best: String? = null
        for (i in 0 until list.length()) {
            val r = list.getJSONObject(i)
            if (r.optBoolean("draft", false)) continue
            if (!pre && (r.optBoolean("prerelease", false) || r.optBoolean("upcoming_release", false))) continue
            val v = versionOf(r.optString("tag_name"))
            if (best == null || isNewer(v, best)) best = v
        }
        return best
    }

    private fun notify(items: List<String>) {
        val ctx = applicationContext
        val nm = ctx.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            nm.createNotificationChannel(
                NotificationChannel(CHANNEL, "App updates", NotificationManager.IMPORTANCE_DEFAULT).apply {
                    description = "New versions of the apps Pakyard watches"
                }
            )
        }
        val launch = ctx.packageManager.getLaunchIntentForPackage(ctx.packageName)
        val tap = launch?.let {
            PendingIntent.getActivity(ctx, 0, it, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        }
        val text = if (items.size == 1) "Update ready: ${items[0]}" else "Updates ready: ${items.joinToString(", ")}"
        val n = NotificationCompat.Builder(ctx, CHANNEL)
            .setSmallIcon(ctx.applicationInfo.icon)
            .setContentTitle("Pakyard")
            .setContentText(text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(text))
            .setAutoCancel(true)
            .setContentIntent(tap)
            .build()
        try {
            NotificationManagerCompat.from(ctx).notify(NOTIFICATION_ID, n)
        } catch (e: SecurityException) {
            // Notifications are turned off for Pakyard.
        }
    }

    companion object {
        const val PREFS = "pakyard_background"
        const val CHANNEL = "pakyard_updates"
        const val NOTIFICATION_ID = 4107
        const val WORK = "pakyard-update-check"

        private val NUM = Regex("""(\d+(?:\.\d+)*)""")

        fun versionOf(tag: String): String = NUM.find(tag)?.value ?: tag

        fun isNewer(a: String, b: String): Boolean {
            val x = NUM.find(a)?.value?.split('.')?.map { it.toLongOrNull() ?: 0 } ?: return false
            val y = NUM.find(b)?.value?.split('.')?.map { it.toLongOrNull() ?: 0 } ?: return false
            for (i in 0 until maxOf(x.size, y.size)) {
                val p = x.getOrElse(i) { 0 }
                val q = y.getOrElse(i) { 0 }
                if (p != q) return p > q
            }
            return false
        }
    }
}
