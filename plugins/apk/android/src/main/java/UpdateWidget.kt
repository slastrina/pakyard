package com.iokig.pakyard.apk

import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.view.View
import android.widget.RemoteViews

/**
 * The home screen widget: how many tracked apps have an update waiting. One cell shows the
 * crate and the number; made wider, it says so in words. A tap opens the Updates page.
 *
 * It only draws what the last check found (Pakyard's own, or the background one), so it
 * costs no battery or requests of its own.
 */
class UpdateWidget : AppWidgetProvider() {
    override fun onUpdate(context: Context, manager: AppWidgetManager, ids: IntArray) {
        for (id in ids) draw(context, manager, id)
    }

    override fun onAppWidgetOptionsChanged(context: Context, manager: AppWidgetManager, id: Int, options: Bundle) {
        draw(context, manager, id)
    }

    companion object {
        /** The ids of the apps with an update waiting, in the background check's prefs. */
        const val WAITING = "waiting"
        const val OPEN = "com.iokig.pakyard.OPEN"
        /** Wider than one cell on any launcher grid. */
        private const val WIDE_DP = 110

        fun waiting(context: Context): Set<String> =
            context.getSharedPreferences(UpdateWorker.PREFS, Context.MODE_PRIVATE).getStringSet(WAITING, emptySet())!!

        fun save(context: Context, ids: Set<String>) {
            context.getSharedPreferences(UpdateWorker.PREFS, Context.MODE_PRIVATE)
                .edit().putStringSet(WAITING, ids.toSet()).apply()
            val manager = AppWidgetManager.getInstance(context) ?: return
            for (id in manager.getAppWidgetIds(ComponentName(context, UpdateWidget::class.java))) draw(context, manager, id)
        }

        /** Opens Pakyard at `page` ("updates", "settings"). */
        fun open(context: Context, page: String): PendingIntent? {
            val launch = context.packageManager.getLaunchIntentForPackage(context.packageName) ?: return null
            launch.putExtra(OPEN, page)
            return PendingIntent.getActivity(context, page.hashCode(), launch, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        }

        private fun draw(context: Context, manager: AppWidgetManager, id: Int) {
            val n = waiting(context).size
            val wide = manager.getAppWidgetOptions(id).getInt(AppWidgetManager.OPTION_APPWIDGET_MIN_WIDTH, 0) >= WIDE_DP
            val v = RemoteViews(context.packageName, if (wide) R.layout.pakyard_widget_wide else R.layout.pakyard_widget)
            val number = if (n > 99) "99+" else n.toString()
            val words = if (n == 0) context.getString(R.string.pakyard_widget_none)
                else context.resources.getQuantityString(R.plurals.pakyard_widget_waiting, n, n)
            v.setTextViewText(R.id.pakyard_widget_count, number)
            v.setViewVisibility(R.id.pakyard_widget_count, if (n == 0) View.GONE else View.VISIBLE)
            if (wide) v.setTextViewText(R.id.pakyard_widget_text, words)
            v.setContentDescription(R.id.pakyard_widget_root, "Pakyard: $words")
            open(context, "updates")?.let { v.setOnClickPendingIntent(R.id.pakyard_widget_root, it) }
            manager.updateAppWidget(id, v)
        }
    }
}
