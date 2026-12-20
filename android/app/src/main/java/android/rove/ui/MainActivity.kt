package android.rove.ui

import android.annotation.SuppressLint
import android.os.Bundle
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.appcompat.app.AppCompatActivity
import android.rove.R

/**
 * Shell only: loads the **official Rove desktop UI** (desktop/ React build)
 * from assets/rove-ui. No custom Accounts/edit screens — that UI is Rove's.
 *
 * Outside Tauri the frontend uses its built-in browser mock backend
 * (desktop/src/lib/mock.ts), same as `npm run dev` in a plain browser.
 */
class MainActivity : AppCompatActivity() {
    private lateinit var Web: WebView

    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(SavedInstanceState: Bundle?) {
        super.onCreate(SavedInstanceState)
        Web = WebView(this)
        setContentView(Web)

        val Settings: WebSettings = Web.settings
        Settings.javaScriptEnabled = true
        Settings.domStorageEnabled = true
        Settings.databaseEnabled = true
        Settings.allowFileAccess = true
        Settings.allowContentAccess = true
        Settings.mediaPlaybackRequiresUserGesture = false
        Settings.mixedContentMode = WebSettings.MIXED_CONTENT_COMPATIBILITY_MODE
        Settings.cacheMode = WebSettings.LOAD_DEFAULT

        Web.webViewClient = object : WebViewClient() {
            override fun shouldOverrideUrlLoading(view: WebView?, request: WebResourceRequest?): Boolean {
                return false
            }
        }
        Web.webChromeClient = WebChromeClient()

        // Official Rove UI packaged by CI from desktop/ (vite build, base "./")
        Web.loadUrl("file:///android_asset/rove-ui/index.html")
    }

    @Deprecated("Deprecated in Java")
    override fun onBackPressed() {
        if (this::Web.isInitialized && Web.canGoBack()) {
            Web.goBack()
        } else {
            @Suppress("DEPRECATION")
            super.onBackPressed()
        }
    }
}
