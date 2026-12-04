package com.amarokmane.manemessenger

import android.app.Activity
import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

@InvokeArg
class SecureStoreSetArgs {
  lateinit var value: String
}

@TauriPlugin
class SecureStorePlugin(private val activity: Activity) : Plugin(activity) {
  @Command
  fun set(invoke: Invoke) {
    val args = invoke.parseArgs(SecureStoreSetArgs::class.java)
    SecureStore.set(activity, args.value)
    invoke.resolve()
  }

  @Command
  fun get(invoke: Invoke) {
    val result = JSObject()
    SecureStore.get(activity)?.let { result.put("value", it) }
    invoke.resolve(result)
  }

  @Command
  fun delete(invoke: Invoke) {
    SecureStore.delete(activity)
    invoke.resolve()
  }
}

private object SecureStore {
  private const val PREFS = "mm_secure"
  private const val ALIAS = "mm_session"
  private const val DATA = "data"
  private const val IV = "iv"

  private fun prefs(context: Context) =
    context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

  private fun key(): SecretKey {
    val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
    (store.getEntry(ALIAS, null) as? KeyStore.SecretKeyEntry)?.let { return it.secretKey }

    val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
    generator.init(
      KeyGenParameterSpec.Builder(
        ALIAS,
        KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
      )
        .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
        .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
        .setKeySize(256)
        .build(),
    )
    return generator.generateKey()
  }

  fun set(context: Context, value: String) {
    val cipher = Cipher.getInstance("AES/GCM/NoPadding")
    cipher.init(Cipher.ENCRYPT_MODE, key())
    val encrypted = cipher.doFinal(value.toByteArray(Charsets.UTF_8))
    prefs(context)
      .edit()
      .putString(DATA, Base64.encodeToString(encrypted, Base64.NO_WRAP))
      .putString(IV, Base64.encodeToString(cipher.iv, Base64.NO_WRAP))
      .apply()
  }

  fun get(context: Context): String? {
    val stored = prefs(context)
    val data = stored.getString(DATA, null) ?: return null
    val iv = stored.getString(IV, null) ?: return null
    return try {
      val cipher = Cipher.getInstance("AES/GCM/NoPadding")
      cipher.init(
        Cipher.DECRYPT_MODE,
        key(),
        GCMParameterSpec(128, Base64.decode(iv, Base64.NO_WRAP)),
      )
      String(cipher.doFinal(Base64.decode(data, Base64.NO_WRAP)), Charsets.UTF_8)
    } catch (_: Exception) {
      // Ключ мог быть отозван: старые данные больше не читаются.
      delete(context)
      null
    }
  }

  fun delete(context: Context) {
    prefs(context).edit().remove(DATA).remove(IV).apply()
    val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
    if (store.containsAlias(ALIAS)) store.deleteEntry(ALIAS)
  }
}
