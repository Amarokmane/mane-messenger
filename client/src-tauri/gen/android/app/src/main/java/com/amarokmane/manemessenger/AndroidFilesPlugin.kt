package com.amarokmane.manemessenger

import android.app.Activity
import android.content.ContentValues
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import androidx.core.content.FileProvider
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File

@InvokeArg
class SaveArgs {
  lateinit var path: String
  lateinit var name: String
  lateinit var mime: String
}

@InvokeArg
class OpenArgs {
  lateinit var path: String
  lateinit var mime: String
}

@TauriPlugin
class AndroidFilesPlugin(private val activity: Activity) : Plugin(activity) {
  @Command
  fun saveToDownloads(invoke: Invoke) {
    try {
      val args = invoke.parseArgs(SaveArgs::class.java)
      val location = FileBridge.saveToDownloads(activity, File(args.path), args.name, args.mime)
      invoke.resolve(JSObject().put("location", location))
    } catch (error: Exception) {
      invoke.reject(error.message ?: "Не удалось сохранить файл")
    }
  }

  @Command
  fun openFile(invoke: Invoke) {
    try {
      val args = invoke.parseArgs(OpenArgs::class.java)
      FileBridge.open(activity, File(args.path), args.mime)
      invoke.resolve()
    } catch (error: Exception) {
      invoke.reject(error.message ?: "Не удалось открыть файл")
    }
  }

  @Command
  fun shareFile(invoke: Invoke) {
    try {
      val args = invoke.parseArgs(OpenArgs::class.java)
      FileBridge.share(activity, File(args.path), args.mime)
      invoke.resolve()
    } catch (error: Exception) {
      invoke.reject(error.message ?: "Не удалось поделиться файлом")
    }
  }
}

object FileBridge {
  fun saveToDownloads(activity: Activity, source: File, name: String, mime: String): String {
    if (!source.isFile) throw IllegalArgumentException("Файл не найден")

    val displayName = name.substringAfterLast('/').ifBlank { source.name }

    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
      val resolver = activity.contentResolver
      val values = ContentValues().apply {
        put(MediaStore.Downloads.DISPLAY_NAME, displayName)
        put(MediaStore.Downloads.MIME_TYPE, mime)
        put(MediaStore.Downloads.RELATIVE_PATH, Environment.DIRECTORY_DOWNLOADS)
        put(MediaStore.Downloads.IS_PENDING, 1)
      }
      val uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)
        ?: throw IllegalStateException("MediaStore не принял файл")
      try {
        resolver.openOutputStream(uri)?.use { output ->
          source.inputStream().use { input -> input.copyTo(output) }
        } ?: throw IllegalStateException("Не удалось открыть поток записи")
        values.clear()
        values.put(MediaStore.Downloads.IS_PENDING, 0)
        resolver.update(uri, values, null, null)
      } catch (error: Exception) {
        resolver.delete(uri, null, null)
        throw error
      }
      return uri.toString()
    }

    // Android 8–9: без WRITE_EXTERNAL_STORAGE пишем в личный каталог приложения.
    val dir = activity.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS) ?: activity.filesDir
    val target = uniqueFile(dir, displayName)
    source.copyTo(target, overwrite = false)
    return target.absolutePath
  }

  fun open(activity: Activity, file: File, mime: String) {
    val intent = Intent(Intent.ACTION_VIEW).apply {
      setDataAndType(uri(activity, file), mime)
      addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
    }
    activity.startActivity(intent)
  }

  fun share(activity: Activity, file: File, mime: String) {
    val intent = Intent(Intent.ACTION_SEND).apply {
      type = mime
      putExtra(Intent.EXTRA_STREAM, uri(activity, file))
      addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
    }
    activity.startActivity(Intent.createChooser(intent, "Отправить файл"))
  }

  private fun uri(activity: Activity, file: File): Uri =
    FileProvider.getUriForFile(activity, "${activity.packageName}.fileprovider", file)

  private fun uniqueFile(dir: File, name: String): File {
    dir.mkdirs()
    var candidate = File(dir, name)
    var index = 1
    val dot = name.lastIndexOf('.')
    val stem = if (dot > 0) name.substring(0, dot) else name
    val suffix = if (dot > 0) name.substring(dot) else ""
    while (candidate.exists()) {
      candidate = File(dir, "$stem ($index)$suffix")
      index += 1
    }
    return candidate
  }
}
