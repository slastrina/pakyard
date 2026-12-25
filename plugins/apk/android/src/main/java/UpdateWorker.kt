package com.iokig.pakyard.apk

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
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
 * newest version, posts one notification for anything it hasn't announced before, and keeps
 * the widget's count current. Nothing goes anywhere but the release sites.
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
        // An app that can't be checked now keeps its place in the widget's count.
        val before = UpdateWidget.waiting(applicationContext)
        val waiting = mutableSetOf<String>()
        val limited = mutableMapOf<String, Int>() // host → apps not checked

        for (i in 0 until apps.length()) {
            val app = apps.getJSONObject(i)
            val id = app.optString("id")
            val host = app.getJSONObject("repo").optString("host")
            val latest = if (host in limited) null else try {
                newest(app, tokens)
            } catch (e: RateLimited) {
                limited[host] = 0
                null
            } catch (e: Exception) { null }
            if (host in limited) limited[host] = limited[host]!! + 1
            if (latest == null) {
                if (id in before) waiting.add(id)
                continue
            }
            var installed = app.optString("installed", "")
            val pkg = app.optString("androidPackage", "")
            if (pkg.isNotEmpty()) {
                try {
                    installed = applicationContext.packageManager.getPackageInfo(pkg, 0).versionName ?: installed
                } catch (e: PackageManager.NameNotFoundException) {
                } catch (e: SecurityException) {
                }
            }
            if (installed.isEmpty() || !isNewer(latest, installed) || latest == app.optString("skip", "")) continue
            waiting.add(id)
            val key = "$id@$latest"
            if (announced.add(key)) fresh.add(app.optString("name") + " " + latest)
        }
        prefs.edit().putStringSet("announced", announced).apply()
        UpdateWidget.save(applicationContext, waiting)
        if (prefs.getBoolean("notify", true)) {
            if (fresh.isNotEmpty()) notify(fresh)
            for ((host, n) in limited) {
                val hasToken = tokens.optString(host, "").isNotEmpty()
                notifyLimited(applicationContext, host, n, hasToken)
            }
        }
        return Result.success()
    }

    private class RateLimited : Exception()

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
            if (c.responseCode == 403 || c.responseCode == 429) throw RateLimited()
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
        if (kind == "fdroid") {
            val base = if (host == "f-droid.org") "https://f-droid.org" else "https://$host/fdroid"
            val pkg = JSONObject(get("$base/api/v1/packages/$path", kind, null))
            val suggested = pkg.optString("suggestedVersionCode").toLongOrNull() ?: Long.MAX_VALUE
            val builds = pkg.optJSONArray("packages") ?: return null
            var newest: String? = null
            for (i in 0 until builds.length()) {
                val b = builds.getJSONObject(i)
                // Newer than the store suggests: a beta.
                if (!pre && (b.optString("versionCode").toLongOrNull() ?: 0) > suggested) continue
                val v = versionOf(b.optString("versionName"))
                if (newest == null || isNewer(v, newest)) newest = v
            }
            return newest
        }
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
        channel(ctx)
        val tap = UpdateWidget.open(ctx, "updates")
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
        const val LIMITED_ID = 4108
        const val WORK = "pakyard-update-check"
        private const val DAY = 24 * 60 * 60 * 1000L

        private fun channel(ctx: Context) {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
            (ctx.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager).createNotificationChannel(
                NotificationChannel(CHANNEL, "App updates", NotificationManager.IMPORTANCE_DEFAULT).apply {
                    description = "New versions of the apps Pakyard watches"
                }
            )
        }

        /** How to make a token for each host; none for hosts Pakyard has no page for. */
        fun tokenHelp(host: String): String? = when (host) {
            "github.com" -> "https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/creating-a-personal-access-token"
            "gitlab.com" -> "https://docs.gitlab.com/user/profile/personal_access_tokens/"
            "codeberg.org" -> "https://docs.codeberg.org/advanced/access-token/"
            else -> null
        }

        /**
         * A host is limiting requests: at most one notification a day each. Without a token,
         * a tap opens the host's page on making one; with one already, Pakyard's settings.
         */
        fun notifyLimited(ctx: Context, host: String, count: Int, hasToken: Boolean) {
            val prefs = ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            val now = System.currentTimeMillis()
            if (now - prefs.getLong("limited:$host", 0) < DAY) return
            prefs.edit().putLong("limited:$host", now).apply()
            channel(ctx)
            val who = when (host) { "github.com" -> "GitHub"; "gitlab.com" -> "GitLab"; "codeberg.org" -> "Codeberg"; else -> host }
            val apps = if (count == 1) "1 app wasn't checked" else "$count apps weren't checked"
            val help = if (hasToken) null else tokenHelp(host)
            val text = when {
                hasToken -> "$apps. The limit resets by itself, and Pakyard tries again at the next check."
                help != null -> "$apps. A free access token fixes this: tap to see how to make one, then paste it in Pakyard's Settings, under Access tokens."
                else -> "$apps. An access token for $host, in Pakyard's Settings, raises the limit."
            }
            val tap = if (help != null) {
                PendingIntent.getActivity(ctx, host.hashCode(), Intent(Intent.ACTION_VIEW, Uri.parse(help)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
                    PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
            } else UpdateWidget.open(ctx, "settings")
            val n = NotificationCompat.Builder(ctx, CHANNEL)
                .setSmallIcon(ctx.applicationInfo.icon)
                .setContentTitle("$who is limiting update checks")
                .setContentText(text)
                .setStyle(NotificationCompat.BigTextStyle().bigText(text))
                .setAutoCancel(true)
                .setContentIntent(tap)
                .build()
            try {
                NotificationManagerCompat.from(ctx).notify(host, LIMITED_ID, n)
            } catch (e: SecurityException) {
                // Notifications are turned off for Pakyard.
            }
        }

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
