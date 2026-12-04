package com.amarokmane.manemessenger

import android.app.Activity
import android.content.Intent
import android.content.pm.ActivityInfo
import android.net.Uri
import android.provider.Settings
import androidx.core.content.FileProvider
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.Plugin
import java.io.File

@InvokeArg
class FullscreenArgs {
  var enter: Boolean = false
}

@InvokeArg
class InstallArgs {
  lateinit var path: String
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

  @Command
  fun installApk(invoke: Invoke) {
    val args = invoke.parseArgs(InstallArgs::class.java)
    val file = File(args.path)

    if (!file.isFile) {
      invoke.reject("APK не найден")
      return
    }

    if (!activity.packageManager.canRequestPackageInstalls()) {
      // Открываем настройки «Установка неизвестных приложений» для этого пакета.
      activity.startActivity(
        Intent(
          Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
          Uri.parse("package:${activity.packageName}"),
        ),
      )
      invoke.reject("install_permission")
      return
    }

    try {
      val uri = FileProvider.getUriForFile(
        activity,
        "${activity.packageName}.fileprovider",
        file,
      )
      val intent = Intent(Intent.ACTION_VIEW).apply {
        setDataAndType(uri, "application/vnd.android.package-archive")
        addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
      }
      activity.startActivity(intent)
      invoke.resolve()
    } catch (error: Exception) {
      invoke.reject(error.message ?: "Не удалось запустить установщик")
    }
  }
}
