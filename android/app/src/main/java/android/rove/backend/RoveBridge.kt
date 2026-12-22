package android.rove.backend

import android.os.Handler
import android.os.Looper
import android.util.Base64
import android.util.Log
import android.webkit.JavascriptInterface
import android.webkit.WebView
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

class RoveBridge(
    private val Web: WebView,
    private val Backend: RoveBackend,
) {
    private val Main = Handler(Looper.getMainLooper())
    private val Executor = Executors.newCachedThreadPool()
    private val Poller: ScheduledExecutorService = Executors.newSingleThreadScheduledExecutor()
    private val Started = AtomicBoolean(false)

    init {
        Backend.SetOnSessionsChanged { PushState() }
        StartPolling()
    }

    fun StartPolling() {
        if (!Started.compareAndSet(false, true)) return
        Poller.scheduleAtFixedRate({ PushState() }, 800, 1500, TimeUnit.MILLISECONDS)
    }

    fun PushState() {
        try {
            val Instances = Backend.ListInstances()
            val Logs = Backend.DrainLogs()
            Emit("rove://instances", Instances)
            if (Logs.length() > 0) Emit("rove://logs", Logs)
        } catch (E: Exception) {
            Log.w(Tag, "PushState: ${E.message}")
        }
    }

    fun Emit(Event: String, Payload: Any?) {
        val Json = encode(Payload)
        val B64 = Base64.encodeToString(Json.toByteArray(Charsets.UTF_8), Base64.NO_WRAP)
        val EventB64 = Base64.encodeToString(Event.toByteArray(Charsets.UTF_8), Base64.NO_WRAP)
        val Script =
            """
            (function(){
              try {
                var ev = atob("$EventB64");
                var payload = JSON.parse(atob("$B64"));
                window.dispatchEvent(new CustomEvent("androver-event", {
                  detail: { event: ev, payload: payload }
                }));
              } catch (e) { console.warn("AndRove emit failed", e); }
            })();
            """.trimIndent()
        Main.post {
            try { Web.evaluateJavascript(Script, null) } catch (E: Exception) {
                Log.w(Tag, "evaluateJavascript: ${E.message}")
            }
        }
    }

    @JavascriptInterface
    fun invoke(Cmd: String, ArgsJson: String): String {
        return try {
            val Args = if (ArgsJson.isBlank()) JSONObject() else JSONObject(ArgsJson)
            val Result = when (Cmd) {
                "logs_poll" -> Backend.DrainLogs()
                "instances_list" -> Backend.ListInstances()
                else -> Backend.Handle(Cmd, Args)
            }
            if (Cmd == "launch") PushState()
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
                if (Cmd == "launch") {
                    try { Thread.sleep(250) } catch (_: Exception) {}
                    PushState()
                }
                Pair(true, encode(Result))
            } catch (E: Exception) {
                Pair(false, JSONObject().put("message", E.message ?: "error").toString())
            }
            val Ok = PairResult.first
            val Json = PairResult.second
            val B64 = Base64.encodeToString(Json.toByteArray(Charsets.UTF_8), Base64.NO_WRAP)
            val Script =
                """
                (function(){
                  try {
                    var data = JSON.parse(atob("$B64"));
                    if (window.AndRoveOnResult) window.AndRoveOnResult("$CallbackId", $Ok, data);
                  } catch (e) {
                    if (window.AndRoveOnResult) window.AndRoveOnResult("$CallbackId", false, {message: String(e)});
                  }
                })();
                """.trimIndent()
            Main.post { Web.evaluateJavascript(Script, null) }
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

    companion object { private const val Tag = "RoveBridge" }
}
