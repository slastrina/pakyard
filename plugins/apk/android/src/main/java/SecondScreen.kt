package com.iokig.pakyard.apk

import android.app.Activity
import android.app.Presentation
import android.content.Context
import android.graphics.Color
import android.graphics.Typeface
import android.hardware.display.DisplayManager
import android.os.Bundle
import android.util.TypedValue
import android.view.Display
import android.view.Gravity
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import org.json.JSONObject

/**
 * Dual-screen handhelds and phones with a second display (the AYN Thor's lower screen, a
 * cast display): the list of what needs updating, on whichever display Pakyard isn't using.
 */
class SecondScreen(private val activity: Activity) {
    private var presentation: Board? = null

    fun otherDisplay(): Display? {
        val dm = activity.getSystemService(Context.DISPLAY_SERVICE) as DisplayManager
        val mine = activity.windowManager.defaultDisplay.displayId
        // Android only lets presentations go on a secondary display, never the built-in one.
        return dm.displays.firstOrNull {
            it.displayId != mine && it.displayId != Display.DEFAULT_DISPLAY && it.state != Display.STATE_OFF
        }
    }

    fun show(data: JSONObject): Boolean {
        val display = otherDisplay() ?: run { hide(); return false }
        val p = presentation
        if (p == null || p.display.displayId != display.displayId || !p.isShowing) {
            p?.dismiss()
            presentation = Board(activity, display).also { it.show() }
        }
        presentation!!.render(data)
        return true
    }

    fun hide() {
        presentation?.dismiss()
        presentation = null
    }

    private class Board(context: Context, display: Display) : Presentation(context, display) {
        private lateinit var list: LinearLayout
        private lateinit var title: TextView
        private lateinit var sub: TextView

        private fun dp(v: Float) = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_DIP, v, context.resources.displayMetrics).toInt()

        override fun onCreate(savedInstanceState: Bundle?) {
            super.onCreate(savedInstanceState)
            val root = LinearLayout(context).apply {
                orientation = LinearLayout.VERTICAL
                setBackgroundColor(Color.parseColor("#16150F"))
                setPadding(dp(22f), dp(20f), dp(22f), dp(16f))
            }
            title = TextView(context).apply {
                setTextColor(Color.parseColor("#F29A2E"))
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 24f)
                typeface = Typeface.DEFAULT_BOLD
            }
            sub = TextView(context).apply {
                setTextColor(Color.parseColor("#A39B88"))
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
                setPadding(0, dp(2f), 0, dp(12f))
            }
            list = LinearLayout(context).apply { orientation = LinearLayout.VERTICAL }
            root.addView(title)
            root.addView(sub)
            root.addView(ScrollView(context).apply { addView(list) }, LinearLayout.LayoutParams(-1, 0, 1f))
            setContentView(root)
        }

        fun render(data: JSONObject) {
            title.text = data.optString("title", "Pakyard")
            sub.text = data.optString("subtitle", "")
            list.removeAllViews()
            val items = data.optJSONArray("items") ?: return
            for (i in 0 until items.length()) {
                val it = items.getJSONObject(i)
                val row = LinearLayout(context).apply {
                    orientation = LinearLayout.HORIZONTAL
                    gravity = Gravity.CENTER_VERTICAL
                    setPadding(0, dp(9f), 0, dp(9f))
                }
                row.addView(TextView(context).apply {
                    text = it.optString("name")
                    setTextColor(Color.parseColor("#F1EBDD"))
                    setTextSize(TypedValue.COMPLEX_UNIT_SP, 17f)
                    typeface = Typeface.DEFAULT_BOLD
                    maxLines = 1
                }, LinearLayout.LayoutParams(0, -2, 1f))
                row.addView(TextView(context).apply {
                    val from = it.optString("from")
                    text = if (from.isEmpty()) it.optString("to") else "$from → ${it.optString("to")}"
                    setTextColor(Color.parseColor("#F29A2E"))
                    setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
                    typeface = Typeface.MONOSPACE
                })
                list.addView(row)
            }
        }
    }
}
