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
import android.rove.RoveApp
import android.rove.backend.RoveBackend
import android.rove.backend.RoveBridge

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

        val Backend = RoveBackend(applicationContext, (application as RoveApp).Profiles)
        Web.addJavascriptInterface(RoveBridge(Web, Backend), "AndRoveBridge")

        val Settings = Web.settings
        Settings.javaScriptEnabled = true
        Settings.domStorageEnabled = true
        Settings.databaseEnabled = true
        Settings.allowFileAccess = true
        Settings.allowContentAccess = true
        Settings.mixedContentMode = WebSettings.MIXED_CONTENT_ALWAYS_ALLOW
        Settings.cacheMode = WebSettings.LOAD_DEFAULT

        Web.webViewClient = object : WebViewClient() {
            override fun shouldInterceptRequest(
                View: WebView?,
                Request: WebResourceRequest?,
            ): WebResourceResponse? {
                return Request?.url?.let { AssetLoader.shouldInterceptRequest(it) }
            }

            private fun InstallTrampoline(View: WebView?) {
                // Must exist BEFORE React init() fires invokeAsync, or boot hangs on "starting rove…".
                View?.evaluateJavascript(
                    """
                    (function(){
                      window.__ANDROVE_ASYNC__ = window.__ANDROVE_ASYNC__ || new Map();
                      window.AndRoveOnResult = function(id, ok, body) {
                        var entry = window.__ANDROVE_ASYNC__ && window.__ANDROVE_ASYNC__.get(id);
                        if (!entry) {
                          console.warn('AndRoveOnResult: no pending callback', id);
                          return;
                        }
                        window.__ANDROVE_ASYNC__.delete(id);
                        try {
                          var data = body;
                          if (typeof body === 'string') {
                            try { data = JSON.parse(body); } catch (_) { data = body; }
                          }
                          if (ok) entry.resolve(data);
                          else entry.reject(new Error((data && (data.message || data.error)) || String(body)));
                        } catch (e) {
                          if (ok) entry.resolve(body);
                          else entry.reject(e);
                        }
                      };
                      window.__ANDROVE_HOOKED__ = true;
                    })();
                    """.trimIndent(),
                    null,
                )
            }

            override fun onPageStarted(View: WebView?, Url: String?, Favicon: android.graphics.Bitmap?) {
                super.onPageStarted(View, Url, Favicon)
                InstallTrampoline(View)
                Log.i(Tag, "page started $Url")
            }

            override fun onPageFinished(View: WebView?, Url: String?) {
                super.onPageFinished(View, Url)
                InstallTrampoline(View)
                Log.i(Tag, "page finished $Url")
            }
        }
        Web.webChromeClient = object : WebChromeClient() {
            override fun onConsoleMessage(Message: ConsoleMessage?): Boolean {
                if (Message != null) {
                    Log.i(Tag, "console ${Message.message()}")
                }
                return true
            }
        }

        // Official Rove UI; backend is AndRoveBridge (not mock)
        Web.loadUrl("https://appassets.androidplatform.net/assets/rove-ui/index.html")
    }

    @Deprecated("Deprecated in Java")
    override fun onBackPressed() {
        if (this::Web.isInitialized && Web.canGoBack()) Web.goBack()
        else {
            @Suppress("DEPRECATION")
            super.onBackPressed()
        }
    }

    companion object {
        private const val Tag = "AndRoveWebView"
    }
}
