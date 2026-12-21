package android.rove.ui

import android.annotation.SuppressLint
import android.graphics.Color
import android.os.Bundle
import android.util.Log
import android.webkit.ConsoleMessage
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.appcompat.app.AppCompatActivity
import androidx.webkit.WebViewAssetLoader

/**
 * Hosts the **official Rove desktop UI** (React build from desktop/).
 *
 * White-screen fix: do NOT use file:///android_asset (ES modules fail there).
 * Use WebViewAssetLoader so scripts load as https://appassets.androidplatform.net/...
 */
class MainActivity : AppCompatActivity() {
    private lateinit var Web: WebView

    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(SavedInstanceState: Bundle?) {
        super.onCreate(SavedInstanceState)

        WebView.setWebContentsDebuggingEnabled(true)

        val AssetLoader = WebViewAssetLoader.Builder()
            .addPathHandler("/assets/", WebViewAssetLoader.AssetsPathHandler(this))
            .build()

        Web = WebView(this)
        Web.setBackgroundColor(Color.parseColor("#0e0e16"))
        setContentView(Web)

        val Settings = Web.settings
        Settings.javaScriptEnabled = true
        Settings.domStorageEnabled = true
        Settings.databaseEnabled = true
        Settings.allowFileAccess = true
        Settings.allowContentAccess = true
        Settings.mediaPlaybackRequiresUserGesture = false
        Settings.mixedContentMode = WebSettings.MIXED_CONTENT_ALWAYS_ALLOW
        Settings.cacheMode = WebSettings.LOAD_DEFAULT
        Settings.useWideViewPort = true
        Settings.loadWithOverviewMode = true
        Settings.builtInZoomControls = false
        Settings.displayZoomControls = false
        // Needed for modern Vite/React bundles on older WebViews
        Settings.javaScriptCanOpenWindowsAutomatically = true

        Web.webViewClient = object : WebViewClient() {
            override fun shouldInterceptRequest(
                View: WebView?,
                Request: WebResourceRequest?,
            ): WebResourceResponse? {
                val Url = Request?.url ?: return null
                return AssetLoader.shouldInterceptRequest(Url)
            }

            override fun onPageFinished(View: WebView?, Url: String?) {
                super.onPageFinished(View, Url)
                Log.i(Tag, "page finished: $Url")
            }

            override fun onReceivedError(
                View: WebView?,
                ErrorCode: Int,
                Description: String?,
                FailingUrl: String?,
            ) {
                Log.e(Tag, "error $ErrorCode $Description url=$FailingUrl")
            }
        }

        Web.webChromeClient = object : WebChromeClient() {
            override fun onConsoleMessage(Message: ConsoleMessage?): Boolean {
                if (Message != null) {
                    Log.i(Tag, "console ${Message.messageLevel()}: ${Message.message()} @${Message.sourceId()}:${Message.lineNumber()}")
                }
                return true
            }
        }

        // Matches vite base "/assets/rove-ui/" and assets on disk under assets/rove-ui/
        // state=empty: no demo accounts/clients. mock backend only (no Tauri).
        Web.loadUrl("https://appassets.androidplatform.net/assets/rove-ui/index.html?state=empty")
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

    companion object {
        private const val Tag = "AndRoveWebView"
    }
}
