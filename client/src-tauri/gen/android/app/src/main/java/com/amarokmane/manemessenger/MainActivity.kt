package com.amarokmane.manemessenger

import android.os.Bundle
import android.webkit.WebView
import androidx.activity.OnBackPressedCallback
import androidx.activity.enableEdgeToEdge

class MainActivity : TauriActivity() {
  // Сами решаем, что делает «Назад»: сначала навигация внутри SPA.
  override val handleBackNavigation: Boolean = false

  private var webView: WebView? = null

  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)

    onBackPressedDispatcher.addCallback(
      this,
      object : OnBackPressedCallback(true) {
        override fun handleOnBackPressed() {
          val view = webView
          if (view == null) {
            moveTaskToBack(true)
            return
          }

          view.evaluateJavascript(
            "window.__mmBack ? window.__mmBack() : 'root'",
          ) { result ->
            val handled = result?.trim()?.trim('"') == "handled"
            if (!handled) {
              // Корень приложения: уходим в фон, а не завершаем процесс.
              moveTaskToBack(true)
            }
          }
        }
      },
    )
  }

  override fun onWebViewCreate(webView: WebView) {
    this.webView = webView
  }
}
