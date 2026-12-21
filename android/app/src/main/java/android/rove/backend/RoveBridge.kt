package android.rove.backend

import android.os.Handler
import android.os.Looper
import android.util.Base64
import android.webkit.JavascriptInterface
import android.webkit.WebView
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.Executors

/**
 * JavascriptInterface exposed as window.AndRoveBridge.
 * Results for async calls are delivered via window.AndRoveOnResult(id, ok, value)
 * where value is already a JS value (parsed from Base64 JSON) — never a broken
 * escaped string, which previously left the UI on "starting rove…".
 */
class RoveBridge(
    private val Web: WebView,
    private val Backend: RoveBackend,
) {
    private val Main = Handler(Looper.getMainLooper())
    private val Executor = Executors.newCachedThreadPool()

    @JavascriptInterface
    fun invoke(Cmd: String, ArgsJson: String): String {
        return try {
            val Args = if (ArgsJson.isBlank()) JSONObject() else JSONObject(ArgsJson)
            val Result = when (Cmd) {
                "logs_poll" -> Backend.DrainLogs()
                "instances_list" -> Backend.ListInstances()
                else -> Backend.Handle(Cmd, Args)
            }
            encode(Result)
        } catch (E: Exception) {
            JSONObject().put("ok", false).put("error", E.message ?: "error").toString()
        }
    }

    @JavascriptInterface
    fun invokeAsync(Cmd: String, ArgsJson: String, CallbackId: String) {
        Executor.execute {
            val PairResult = try {
                val Args = if (ArgsJson.isBlank()) JSONObject() else JSONObject(ArgsJson)
                val Result = when (Cmd) {
                    "logs_poll" -> Backend.DrainLogs()
                    "instances_list" -> Backend.ListInstances()
                    else -> Backend.Handle(Cmd, Args)
                }
                Pair(true, encode(Result))
            } catch (E: Exception) {
                Pair(
                    false,
                    JSONObject().put("message", E.message ?: "error").toString(),
                )
            }
            val Ok = PairResult.first
            val Json = PairResult.second
            val B64 = Base64.encodeToString(Json.toByteArray(Charsets.UTF_8), Base64.NO_WRAP)
            // Deliver as parsed JSON value so the UI never gets a string-encoded blob.
            val Script =
                """
                (function(){
                  try {
                    var raw = atob("$B64");
                    var data = JSON.parse(raw);
                    if (window.AndRoveOnResult) window.AndRoveOnResult("$CallbackId", $Ok, data);
                  } catch (e) {
                    if (window.AndRoveOnResult) window.AndRoveOnResult("$CallbackId", false, {message: String(e)});
                  }
                })();
                """.trimIndent()
            Main.post {
                Web.evaluateJavascript(Script, null)
            }
        }
    }

    private fun encode(Result: Any?): String {
        return when (Result) {
            null -> "null"
            is String -> JSONObject.quote(Result)
            is Number, is Boolean -> Result.toString()
            is JSONObject -> Result.toString()
            is JSONArray -> Result.toString()
            else -> JSONObject.quote(Result.toString())
        }
    }
}
