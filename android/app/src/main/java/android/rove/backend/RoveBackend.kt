package android.rove.backend

import android.content.Context
import android.rove.model.Profile
import android.rove.model.ProxyConfig
import android.rove.model.ProxyProtocol
import android.rove.net.RobloxApi
import android.rove.net.UserAgent
import android.rove.store.ProfileStore
import android.rove.session.SessionWorkerManager
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger

/** Real IPC backend for Rove UI on Android — not mock.ts. */
class RoveBackend(
    private val AppCtx: Context,
    private val Store: ProfileStore,
) {
    private val Api = RobloxApi()
    private val Sessions = SessionWorkerManager(AppCtx)
    private val SettingsFile = File(AppCtx.filesDir, "settings.json")
    private val ScriptsFile = File(AppCtx.filesDir, "scripts.json")
    private val ScriptsSources = ConcurrentHashMap<String, String>()
    private val Instances = ConcurrentHashMap<Int, JSONObject>()
    private val Logs = mutableListOf<JSONObject>()
    private val NextInstanceId = AtomicInteger(1)
    private val LogSeq = AtomicInteger(1)
    private var Settings: JSONObject = loadSettings()

    init { loadScripts() }

    fun Handle(Cmd: String, Args: JSONObject): Any? {
        return when (Cmd) {
            "app_info" -> JSONObject()
                .put("version", "0.2.0-android")
                .put("worker", if (Sessions.HasWorkerBinary()) Sessions.WorkerPath().absolutePath else "")
                .put("worker_found", Sessions.HasWorkerBinary())
                .put("data_dir", AppCtx.filesDir.absolutePath)
                .put("vault_error", JSONObject.NULL)
                .put("platform", "android")
                .put("arch", System.getProperty("os.arch") ?: "arm64")
            "settings_get" -> Settings
            "settings_set" -> {
                val Patch = Args.optJSONObject("patch")
                if (Patch != null) {
                    Settings = deepMerge(Settings, Patch)
                    SettingsFile.writeText(Settings.toString())
                }
                Settings
            }
            "accounts_list" -> accountsJson()
            "accounts_info" -> JSONObject().put("avatars", JSONObject()).put("presence", JSONObject())
            "accounts_check" -> {
                val Ids = Args.optJSONArray("ids")
                val List = Store.ListAll().map { Profile ->
                    if (Ids != null && !jsonArrayContains(Ids, Profile.Id)) return@map Profile
                    try {
                        val Auth = Api.Authenticated(Profile.Cookie, Profile.Proxy, Profile.Device)
                        val Updated = Profile.copy(
                            UserId = Auth.UserId, Name = Auth.Name, DisplayName = Auth.DisplayName, Status = "valid",
                        )
                        Store.Upsert(Updated)
                        Updated
                    } catch (_: Exception) {
                        val Bad = Profile.copy(Status = "expired")
                        Store.Upsert(Bad)
                        Bad
                    }
                }
                profilesToJson(List)
            }
            "accounts_add" -> accountsAdd(Args)
            "accounts_update" -> accountsUpdate(Args)
            "accounts_remove" -> {
                val Ids = Args.getJSONArray("ids")
                for (I in 0 until Ids.length()) Store.Remove(Ids.getString(I))
                accountsJson()
            }
            "accounts_reorder" -> {
                val Ids = Args.getJSONArray("ids")
                val Map = Store.ListAll().associateBy { it.Id }
                val Ordered = mutableListOf<Profile>()
                for (I in 0 until Ids.length()) Map[Ids.getString(I)]?.let { Ordered.add(it) }
                Store.SaveAll(Ordered)
                accountsJson()
            }
            "vault_retry" -> null
            "games_search" -> {
                val Q = Args.optString("query", "")
                val First = Store.ListAll().firstOrNull()
                Api.SearchGames(Q, First?.Proxy, First?.Device)
            }
            "game_details" -> {
                val PlaceId = when {
                    Args.has("placeId") && !Args.isNull("placeId") -> Args.optLong("placeId")
                    Args.has("place_id") && !Args.isNull("place_id") -> Args.optLong("place_id")
                    else -> 0L
                }
                if (PlaceId <= 0L) throw IllegalArgumentException("Missing place id")
                Api.GameDetails(PlaceId, null, "macos")
            }
            "games_saved" -> JSONObject().put("favorites", JSONArray()).put("recents", JSONArray())
            "game_favorite" -> true
            "servers_list" -> JSONObject().put("servers", JSONArray()).put("next", JSONObject.NULL)
            "scripts_list" -> loadScriptsMeta()
            "script_read" -> ScriptsSources[Args.getString("id")] ?: ""
            "script_create" -> {
                val Id = "s${System.currentTimeMillis()}"
                val Meta = JSONObject().put("id", Id).put("name", Args.optString("name", "untitled"))
                    .put("autoexec", false).put("created", System.currentTimeMillis()).put("updated", System.currentTimeMillis())
                ScriptsSources[Id] = Args.optString("source", "")
                persistScripts(Meta, true)
                Meta
            }
            "script_save" -> {
                ScriptsSources[Args.getString("id")] = Args.optString("source", "")
                persistScriptsSourcesOnly(); null
            }
            "script_rename" -> { updateScriptMeta(Args.getString("id")) { it.put("name", Args.getString("name")) }; null }
            "script_autoexec" -> { updateScriptMeta(Args.getString("id")) { it.put("autoexec", Args.optBoolean("on")) }; null }
            "script_delete" -> {
                ScriptsSources.remove(Args.getString("id"))
                val Arr = loadScriptsMeta(); val Out = JSONArray()
                for (I in 0 until Arr.length()) if (Arr.getJSONObject(I).getString("id") != Args.getString("id")) Out.put(Arr.getJSONObject(I))
                ScriptsFile.writeText(JSONObject().put("meta", Out).put("sources", sourcesJson()).toString()); null
            }
            "launch" -> launch(Args)
            "execute" -> execute(Args)
            "instances_stop", "instances_stop_all", "instances_clear" -> {
                if (Cmd == "instances_stop") {
                    val Ids = Args.optJSONArray("ids")
                    val List = mutableListOf<Int>()
                    if (Ids != null) for (I in 0 until Ids.length()) List.add(Ids.getInt(I))
                    Sessions.Stop(List)
                } else {
                    Sessions.Stop(null)
                }
                null
            }
            "batch_cancel" -> null
            "open_data_dir" -> AppCtx.filesDir.absolutePath
            "demo_mode" -> "off"
            "selftest_enabled" -> false
            // Boot handshake used by desktop/src/lib/store.ts init()
            "instances_list" -> Sessions.ListInstances()
            "logs_get" -> {
                val Limit = Args.optInt("limit", 1500).coerceIn(0, 5000)
                val Arr = Sessions.DrainLogs()
                // DrainLogs returns recent lines; also expose stored buffer if empty
                if (Arr.length() > 0) Arr
                else {
                    val Out = org.json.JSONArray()
                    synchronized(Logs) {
                        val Start = (Logs.size - Limit).coerceAtLeast(0)
                        for (I in Start until Logs.size) Out.put(Logs[I])
                    }
                    Out
                }
            }
            "logs_poll" -> Sessions.DrainLogs()
            else -> throw IllegalArgumentException("Unsupported command on Android backend: $Cmd")
        }
    }

    private fun accountsAdd(Args: JSONObject): JSONArray {
        val Cookies = Args.getJSONArray("cookies")
        val Out = JSONArray()
        for (I in 0 until Cookies.length()) {
            val Raw = Cookies.getString(I)
            try {
                val Auth = Api.Authenticated(Raw, null, "macos")
                val Robux = Api.Robux(Raw, Auth.UserId, null, "macos")
                val Profile = Profile(
                    Id = UUID.randomUUID().toString().replace("-", ""),
                    UserId = Auth.UserId, Name = Auth.Name, DisplayName = Auth.DisplayName,
                    Alias = "", Note = if (Robux != null) "robux=$Robux" else "",
                    Cookie = cleanCookie(Raw), Device = "macos", Proxy = null, Status = "valid",
                )
                Store.Upsert(Profile)
                Out.put(JSONObject().put("index", I).put("ok", true).put("name", Auth.Name)
                    .put("display_name", Auth.DisplayName).put("user_id", Auth.UserId).put("updated", false))
            } catch (E: Exception) {
                Out.put(JSONObject().put("index", I).put("ok", false).put("error", E.message ?: "Auth failed"))
            }
        }
        return Out
    }

    private fun accountsUpdate(Args: JSONObject): JSONArray {
        val Ids = Args.getJSONArray("ids")
        val Patch = Args.getJSONObject("patch")
        for (I in 0 until Ids.length()) {
            val Id = Ids.getString(I)
            val Prev = Store.Get(Id) ?: continue
            var Next = Prev
            if (Patch.has("alias")) Next = Next.copy(Alias = Patch.optString("alias"))
            if (Patch.has("note")) Next = Next.copy(Note = Patch.optString("note"))
            if (Patch.has("device")) Next = Next.copy(Device = UserAgent.NormalizeDevice(Patch.optString("device")))
            if (Patch.has("cookie")) {
                val C = Patch.optString("cookie")
                if (C.isNotBlank()) Next = Next.copy(Cookie = cleanCookie(C))
            }
            if (Patch.has("proxy")) {
                val P = Patch.optJSONObject("proxy")
                Next = if (P == null) Next.copy(Proxy = null) else {
                    val Enabled = P.optBoolean("Enabled", false)
                    val Cfg = ProxyConfig(
                        Enabled = Enabled,
                        Protocol = ProxyProtocol.FromWire(P.optString("Protocol", "http")),
                        Host = P.optString("Host", ""),
                        Port = P.optInt("Port", 0),
                        Username = P.optString("Username", ""),
                        Password = if (P.has("Password")) P.optString("Password") else (Prev.Proxy?.Password ?: ""),
                        Path = P.optString("Path", ""),
                        RemoteDns = P.optBoolean("RemoteDns", true),
                    )
                    if (Enabled) Cfg.Validate()
                    Next.copy(Proxy = if (Enabled || Cfg.Host.isNotBlank()) Cfg else null)
                }
            }
            if (Next.Cookie.isNotBlank() && (Patch.has("device") || Patch.has("proxy") || Patch.has("cookie"))) {
                try {
                    val Auth = Api.Authenticated(Next.Cookie, Next.Proxy, Next.Device)
                    Next = Next.copy(UserId = Auth.UserId, Name = Auth.Name, DisplayName = Auth.DisplayName, Status = "valid")
                } catch (_: Exception) {
                    Next = Next.copy(Status = "expired")
                }
            }
            Store.Upsert(Next)
        }
        return accountsJson()
    }

    private fun launch(Args: JSONObject): String {
        if (!Sessions.HasWorkerBinary()) {
            throw IllegalStateException(
                "Session worker binary is not packaged in this APK (librove_session_worker.so). " +
                    "The CI job must build rust-client for aarch64-linux-android.",
            )
        }
        val Req = Args.optJSONObject("request") ?: throw IllegalArgumentException("missing request")
        val AccountIds = Req.optJSONArray("accounts") ?: JSONArray()
        val Target = Req.optJSONObject("target")
        val PlaceId = Target?.optLong("place_id") ?: 0L
        // org.json optString maps JSON null → the literal string "null", which
        // join_cli then rejects as "invalid public server id". Only pass a real UUID.
        val JobId = ParseOptionalJobId(Target)
        val Opts = Req.optJSONObject("options")
        val Seconds = Opts?.optInt("minutes", 60)?.let { it * 60 } ?: 3600
        val LuaMem = Opts?.optInt("lua_memory_mib", 64) ?: 64
        if (PlaceId <= 0L && JobId == null) {
            throw IllegalArgumentException("Nothing to join: pick a place first")
        }
        val BatchId = java.util.UUID.randomUUID().toString().replace("-", "").take(10)
        for (I in 0 until AccountIds.length()) {
            val AccId = AccountIds.optString(I) ?: continue
            val Profile = Store.Get(AccId) ?: continue
            if (Profile.Cookie.isBlank()) continue
            // Auth check through profile proxy + device UA
            Api.Authenticated(Profile.Cookie, Profile.Proxy, Profile.Device)
            Sessions.Launch(Profile, PlaceId, JobId, Seconds, LuaMem)
        }
        return BatchId
    }

    private fun execute(Args: JSONObject): JSONArray {
        val Ids = Args.getJSONArray("ids")
        val Source = Args.optString("source", "")
        val List = mutableListOf<Int>()
        for (I in 0 until Ids.length()) List.add(Ids.getInt(I))
        return Sessions.Execute(List, Source)
    }

    private fun AppendLog(InstanceId: Int, Level: String, Text: String) {
        synchronized(Logs) {
            Logs.add(JSONObject().put("seq", LogSeq.getAndIncrement()).put("instance", InstanceId)
                .put("ts", System.currentTimeMillis()).put("level", Level).put("text", Text))
        }
    }

    fun DrainLogs(): JSONArray = Sessions.DrainLogs()

    fun ListInstances(): JSONArray = Sessions.ListInstances()

    fun SetOnSessionsChanged(Cb: (() -> Unit)?) {
        Sessions.OnChange = Cb
    }

    private fun accountsJson(): JSONArray = profilesToJson(Store.ListAll())

    private fun profilesToJson(List: List<Profile>): JSONArray {
        val Arr = JSONArray()
        List.forEachIndexed { Index, P ->
            val ProxyJson = P.Proxy?.let {
                JSONObject().put("Enabled", it.Enabled).put("Protocol", it.Protocol.AsWire())
                    .put("Host", it.Host).put("Port", it.Port).put("Username", it.Username)
                    .put("HasPassword", it.Password.isNotEmpty()).put("Path", it.Path).put("RemoteDns", it.RemoteDns)
            }
            Arr.put(JSONObject().put("id", P.Id).put("user_id", P.UserId).put("name", P.Name)
                .put("display_name", P.DisplayName).put("alias", P.Alias).put("note", P.Note)
                .put("group", "").put("color", "").put("favorite", false).put("order", Index)
                .put("added_at", System.currentTimeMillis()).put("checked_at", System.currentTimeMillis())
                .put("status", P.Status).put("robux", JSONObject.NULL)
                .put("device", UserAgent.NormalizeDevice(P.Device))
                .put("proxy", ProxyJson ?: JSONObject.NULL))
        }
        return Arr
    }

    private fun cleanCookie(Raw: String): String {
        var T = Raw.trim().trim('"')
        val Idx = T.indexOf(".ROBLOSECURITY=", ignoreCase = true)
        if (Idx >= 0) T = T.substring(Idx + ".ROBLOSECURITY=".length)
        val Semi = T.indexOf(';'); if (Semi >= 0) T = T.substring(0, Semi)
        return T.trim()
    }

    private fun loadSettings(): JSONObject {
        val Defaults = JSONObject(
            """
            {
              "launch": {
                "lightweight": false,
                "physics": true,
                "lua_memory_mib": 64,
                "minutes": 60,
                "stagger_seconds": 6,
                "auto_rejoin": true,
                "endless": true,
                "server_mode": "same"
              },
              "execution": { "autoexec": true, "clear_on_run": false },
              "appearance": {
                "accent": "lavender",
                "cursor": true,
                "grain": true,
                "reduced_motion": false,
                "sounds": true
              },
              "onboarding": { "completed": true, "skipped": false },
              "identity": { "hwid": "android-androver" }
            }
            """.trimIndent()
        )
        if (!SettingsFile.exists()) return Defaults
        return try {
            deepMerge(Defaults, JSONObject(SettingsFile.readText()))
        } catch (_: Exception) {
            Defaults
        }
    }

    private fun loadScripts() {
        if (!ScriptsFile.exists()) {
            ScriptsSources["s1"] = "-- Rove on Android\nprint(\"hello\")\n"
            val Meta = JSONArray().put(
                JSONObject().put("id", "s1").put("name", "hello world").put("autoexec", false)
                    .put("created", System.currentTimeMillis()).put("updated", System.currentTimeMillis())
            )
            ScriptsFile.writeText(JSONObject().put("meta", Meta).put("sources", sourcesJson()).toString())
            return
        }
        val Root = JSONObject(ScriptsFile.readText())
        val Sources = Root.optJSONObject("sources") ?: JSONObject()
        Sources.keys().forEach { Key -> ScriptsSources[Key] = Sources.getString(Key) }
    }

    private fun loadScriptsMeta(): JSONArray {
        if (!ScriptsFile.exists()) return JSONArray()
        return JSONObject(ScriptsFile.readText()).optJSONArray("meta") ?: JSONArray()
    }

    private fun sourcesJson(): JSONObject {
        val O = JSONObject(); ScriptsSources.forEach { (K, V) -> O.put(K, V) }; return O
    }

    private fun persistScripts(MetaNew: JSONObject, Append: Boolean) {
        val Meta = if (Append) loadScriptsMeta().put(MetaNew) else JSONArray().put(MetaNew)
        ScriptsFile.writeText(JSONObject().put("meta", Meta).put("sources", sourcesJson()).toString())
    }

    private fun persistScriptsSourcesOnly() {
        ScriptsFile.writeText(JSONObject().put("meta", loadScriptsMeta()).put("sources", sourcesJson()).toString())
    }

    private fun updateScriptMeta(Id: String, Mut: (JSONObject) -> Unit) {
        val Meta = loadScriptsMeta(); val Out = JSONArray()
        for (I in 0 until Meta.length()) {
            val O = Meta.getJSONObject(I); if (O.getString("id") == Id) Mut(O); Out.put(O)
        }
        ScriptsFile.writeText(JSONObject().put("meta", Out).put("sources", sourcesJson()).toString())
    }

    private fun jsonArrayContains(Arr: JSONArray, Value: String): Boolean {
        for (I in 0 until Arr.length()) if (Arr.getString(I) == Value) return true
        return false
    }

    private fun deepMerge(Base: JSONObject, Patch: JSONObject): JSONObject {
        val Out = JSONObject(Base.toString())
        Patch.keys().forEach { Key ->
            val V = Patch.get(Key)
            if (V is JSONObject && Out.opt(Key) is JSONObject) Out.put(Key, deepMerge(Out.getJSONObject(Key), V))
            else Out.put(Key, V)
        }
        return Out
    }

    /** Accept only a real Roblox game-server UUID; treat null/"null"/blank as absent. */
    private fun ParseOptionalJobId(Target: JSONObject?): String? {
        if (Target == null || !Target.has("job_id") || Target.isNull("job_id")) return null
        val Raw = Target.opt("job_id") ?: return null
        val S = when (Raw) {
            is String -> Raw.trim()
            else -> Raw.toString().trim()
        }
        if (S.isEmpty() || S.equals("null", ignoreCase = true) || S.equals("undefined", ignoreCase = true)) {
            return null
        }
        val UuidRe = Regex(
            "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$",
        )
        if (!UuidRe.matches(S)) return null
        if (S.replace("-", "").all { it == '0' }) return null
        return S.lowercase()
    }
}
