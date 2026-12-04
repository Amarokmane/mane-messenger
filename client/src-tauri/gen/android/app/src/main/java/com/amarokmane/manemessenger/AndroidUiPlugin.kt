package com.amarokmane.manemessenger

import android.app.Activity
import android.content.pm.ActivityInfo
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.Plugin

@InvokeArg
class FullscreenArgs {
  var enter: Boolean = false
}

@TauriPlugin
class AndroidUiPlugin(private val activity: Activity) : Plugin(activity) {
  @Command
  fun setVideoFullscreen(invoke: Invoke) {
    val args = invoke.parseArgs(FullscreenArgs::class.java)

    activity.runOnUiThread {
      val controller = WindowInsetsControllerCompat(
        activity.window,
        activity.window.decorView,
      )

      if (args.enter) {
        activity.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
        controller.systemBarsBehavior =
          WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        controller.hide(WindowInsetsCompat.Type.systemBars())
      } else {
        // Приложение телефонное: после видео возвращаемся в портрет.
        activity.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
        controller.show(WindowInsetsCompat.Type.systemBars())
      }
    }

    invoke.resolve()
  }
}
