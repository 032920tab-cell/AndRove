package android.rove.backend

import android.os.Handler
import android.os.Looper
import android.webkit.JavascriptInterface
import android.webkit.WebView
import org.json.JSONObject
import java.util.concurrent.Executors

/**
 * window.AndRoveBridge — real backend for the official Rove React UI.
 * UI calls invokeAsync; results return via AndRoveOnResult.
 */
class RoveBridge(
    private val Web: WebView,
    private val Backend: RoveBackend,
) {
    private val Executor = Executors.newFixedThreadPool(4)
    private val Main = Handler(Looper.getMainLooper())

    @JavascriptInterface
    fun invoke(Cmd: String, ArgsJson: String): String {
        return try {
            val Args = if (ArgsJson.isBlank()) JSONObject() else JSONObject(ArgsJson)
            val Result = Backend.Handle(Cmd, Args)
            encode(Result)
        } catch (E: Exception) {
            JSONObject().put("ok", false).put("error", E.message ?: "error").toString()
        }
    }

    @JavascriptInterface
    fun invokeAsync(Cmd: String, ArgsJson: String, CallbackId: String) {
        Executor.execute {
            val Body = try {
                val Args = if (ArgsJson.isBlank()) JSONObject() else JSONObject(ArgsJson)
                // Poll helpers for UI store
                val Result = when (Cmd) {
                    "logs_poll" -> Backend.DrainLogs()
                    "instances_list" -> Backend.ListInstances()
                    else -> Backend.Handle(Cmd, Args)
                }
                Pair(true, encode(Result))
            } catch (E: Exception) {
                Pair(false, JSONObject().put("message", E.message ?: "error").toString())
            }
            val Ok = Body.first
            val Json = Body.second
              .replace("\\", "\\\\")
              .replace("\"", "\\\"")
              .replace("\n", "\\n")
              .replace("\r", "\\r")
            Main.post {
                Web.evaluateJavascript(
                    "window.AndRoveOnResult && window.AndRoveOnResult(\"$CallbackId\", $Ok, \"$Json\");",
                    null,
                )
            }
        }
    }

    private fun encode(Result: Any?): String {
        return when (Result) {
            null -> "null"
            is String -> JSONObject.quote(Result)
            is Number, is Boolean -> Result.toString()
            is JSONObject -> Result.toString()
            is org.json.JSONArray -> Result.toString()
            else -> JSONObject.quote(Result.toString())
        }
    }
}
