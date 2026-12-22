package android.rove.session

import android.content.Context
import android.system.Os
import android.util.Log
import android.rove.model.Profile
import android.rove.model.ProxyConfig
import org.json.JSONArray
import org.json.JSONObject
import java.io.BufferedReader
import java.io.File
import java.io.InputStreamReader
import java.io.OutputStreamWriter
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/**
 * Live session processes (rove-terminal --worker, packaged as librove_session_worker.so).
 *
 * Critical: join_cli on Unix requires credential dir mode 0700 and file 0600.
 * Android defaults (0770/0660) make AccountSession::from_private_file fail immediately
 * with no UI error — that was the silent "no clients running" bug.
 */
class SessionWorkerManager(private val AppCtx: Context) {
    private val NextId = AtomicInteger(1)
    private val LogSeq = AtomicInteger(1)
    private val Workers = ConcurrentHashMap<Int, Worker>()
    private val PendingLogs = CopyOnWriteArrayList<JSONObject>()
    private val IoPool = Executors.newCachedThreadPool()
    private val WatchPool: ScheduledExecutorService = Executors.newSingleThreadScheduledExecutor()

    @Volatile var OnChange: (() -> Unit)? = null

    data class Worker(
        val Id: Int,
        val Process: Process,
        val Stdin: OutputStreamWriter,
        val ProfileId: String,
        val StartedAt: Long = System.currentTimeMillis(),
        @Volatile var LuauReady: Boolean = false,
        @Volatile var Ended: Boolean = false,
        @Volatile var Failed: Boolean = false,
        @Volatile var EndReason: String? = null,
        @Volatile var ExitCode: Int? = null,
        var Label: String = "",
        var PlaceId: Long = 0,
        var UserName: String? = null,
        var DisplayName: String? = null,
        var UserId: Long = 0,
        var GameName: String = "",
        @Volatile var ConnectedAt: Long? = null,
        @Volatile var EndedAt: Long? = null,
        @Volatile var Phase: String = "starting",
        @Volatile var JobId: String? = null,
        @Volatile var Rss: Long = 0,
        @Volatile var PeakRss: Long = 0,
        @Volatile var LoadStage: String? = null,
    )

    /**
     * Android blocks exec from app data paths (/data/user/.../files, cache, …)
     * with errno 13 even when the file is +x (W^X / noexec). The only reliable
     * in-app executable location without root/Shizuku is the package native
     * library dir where PackageManager extracts jniLibs (lib*.so).
     */
    fun WorkerPath(): File {
        val Native = File(AppCtx.applicationInfo.nativeLibraryDir, "librove_session_worker.so")
        if (Native.isFile && Native.length() > 1024) return Native
        // Last-resort: sourceDir's lib folder variants (split APKs / instant)
        val Candidates = listOf(
            File(AppCtx.applicationInfo.nativeLibraryDir),
            File(AppCtx.applicationInfo.dataDir, "lib"),
            File(AppCtx.applicationInfo.sourceDir).parentFile?.let { File(it, "lib/arm64") },
            File(AppCtx.applicationInfo.sourceDir).parentFile?.let { File(it, "lib/arm64-v8a") },
        ).filterNotNull()
        for (Dir in Candidates) {
            val F = File(Dir, "librove_session_worker.so")
            if (F.isFile && F.length() > 1024) return F
        }
        return Native
    }

    fun HasWorkerBinary(): Boolean {
        val P = WorkerPath()
        return P.isFile && P.length() > 1024
    }

    fun Launch(Profile: Profile, PlaceId: Long, JobId: String?, Seconds: Int, LuaMemoryMib: Int): Int {
        val Bin = WorkerPath()
        if (!Bin.isFile || Bin.length() < 1024) {
            throw IllegalStateException(
                "Session worker binary missing (librove_session_worker.so). Rebuild the APK with the Android NDK worker job.",
            )
        }
        // nativeLibraryDir .so is already +x from PackageManager; do not copy it
        // into filesDir (that path is non-executable on modern Android).
        if (!Bin.isFile || Bin.length() < 1024) {
            throw IllegalStateException("Session worker binary missing at ${Bin.absolutePath}")
        }
        try { Bin.setExecutable(true, false) } catch (_: Exception) {}


        val Handoff = File(AppCtx.filesDir, "handoff")
        if (!Handoff.exists()) Handoff.mkdirs()
        ForceOwnerOnlyDir(Handoff)

        val Cred = File(Handoff, "${System.currentTimeMillis()}_${Profile.Id}.cookie")
        Cred.writeText(Profile.Cookie.trim())
        ForceOwnerOnlyFile(Cred)

        // Desktop Rove uses terminal --worker (streams NDJSON phases).
        // join_cli only prints one JSON after the session ends → UI stuck on "starting".
        val Cmd = mutableListOf(
            Bin.absolutePath,
            "--worker",
            "--seconds", Seconds.coerceIn(1, 2_592_000).toString(),
            // Desktop terminal defaults to 512 MiB; tiny heaps fail mid-replication.
            "--lua-memory-mib", LuaMemoryMib.coerceIn(64, 512).toString(),
            "--place-id", PlaceId.toString(),
            "--credential-file", Cred.absolutePath,
        )
        // Only forward a real server UUID. Never pass "null"/blank (join_cli error).
        val CleanJob = JobId?.trim()?.takeIf { S ->
            S.isNotEmpty()
                && !S.equals("null", ignoreCase = true)
                && S.matches(Regex("^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"))
                && S.replace("-", "").any { it != '0' }
        }
        if (CleanJob != null) {
            Cmd.add("--job-id"); Cmd.add(CleanJob.lowercase())
        }

        val Device = Profile.Device.ifBlank { "macos" }
        val Proxy = Profile.Proxy
        var ProxyFilePath: String? = null
        var ProxyUrl: String? = null
        if (Proxy != null && Proxy.Enabled) {
            Proxy.Validate()
            val ProxyFile = File(Handoff, "${System.currentTimeMillis()}.proxy")
            ProxyFile.writeText(Proxy.ToHandoffJson())
            ForceOwnerOnlyFile(ProxyFile)
            ProxyFilePath = ProxyFile.absolutePath
            ProxyUrl = Proxy.ToUrl()
        }

        val Pb = ProcessBuilder(Cmd)
        Pb.directory(AppCtx.filesDir)
        Pb.redirectErrorStream(false)
        val Env = Pb.environment()
        val LibDir = AppCtx.applicationInfo.nativeLibraryDir
        val PrevLd = Env["LD_LIBRARY_PATH"]
        Env["LD_LIBRARY_PATH"] = if (PrevLd.isNullOrBlank()) LibDir else "$LibDir:$PrevLd"
        Env["ROVE_TOLERATE_UNKNOWN_SETS"] = "1"
        // Original Rove defaults to rbx-rtcio (byte-identical Roblox QUIC/TLS).
        // WebTransport /wt H3 CONNECT is rejected by Roblox with HTTP 403
        // (see connection_probe.rs, 2026-12-19). Never force webtransport.
        // Desktop Rove leaves ROVE_TRANSPORT unset → TransportMode::RbxRtcioWt
        // (OpenSSL byte-identical handshake + WebTransport/H3). Forcing
        // "rbx-rtcio-raw" (quic_mux) caused reliable-frame-read-failed on Android
        // after ~3s. Explicit "webtransport" uses rustls and is rejected (HTTP 403).
        Env.remove("ROVE_TRANSPORT")
        // Do NOT blank OPENSSL_CONF — OpenSSL 3.5 shim needs normal defaults.
        Env.remove("OPENSSL_CONF")
        val DataRoot = EnsureRoveDataRoot()
        Env.remove("ROVE_DATA_ROOT")
        Env["ROVE_DATA_ROOT"] = DataRoot.absolutePath
        val Workspace = File(AppCtx.filesDir, "workspace").apply { mkdirs() }
        Env.remove("ROVE_WORKSPACE_DIR")
        Env["ROVE_WORKSPACE_DIR"] = Workspace.absolutePath
        val CaDir = File("/system/etc/security/cacerts")
        if (CaDir.isDirectory) {
            Env["SSL_CERT_DIR"] = CaDir.absolutePath
        }
        Env.remove("ROVE_CLIENT_PLATFORM")
        Env["ROVE_CLIENT_PLATFORM"] = Device
        listOf(
            "ROVE_PROXY_FILE", "ROVE_PROXY_URL", "ALL_PROXY", "HTTPS_PROXY", "HTTP_PROXY",
            "all_proxy", "https_proxy", "http_proxy",
        ).forEach { Env.remove(it) }
        if (ProxyFilePath != null && ProxyUrl != null) {
            Env["ROVE_PROXY_FILE"] = ProxyFilePath
            Env["ROVE_PROXY_URL"] = ProxyUrl
            Env["ALL_PROXY"] = ProxyUrl
            Env["HTTPS_PROXY"] = ProxyUrl
            Env["HTTP_PROXY"] = ProxyUrl
            Env["all_proxy"] = ProxyUrl
            Env["https_proxy"] = ProxyUrl
            Env["http_proxy"] = ProxyUrl
        }

        val Proc = try {
            Pb.start()
        } catch (E: Exception) {
            throw IllegalStateException(
                "Could not start session worker at ${Bin.absolutePath}: ${E.message}. " +
                    "Worker must live under nativeLibraryDir (jniLibs), not filesDir.",
            )
        }

        val Id = NextId.getAndIncrement()
        val Stdin = OutputStreamWriter(Proc.outputStream, Charsets.UTF_8)
        val W = Worker(
            Id = Id,
            Process = Proc,
            Stdin = Stdin,
            ProfileId = Profile.Id,
            Label = Profile.DisplayName.ifBlank { Profile.Name },
            PlaceId = PlaceId,
            UserName = Profile.Name,
            DisplayName = Profile.DisplayName,
            UserId = Profile.UserId,
            GameName = "place $PlaceId",
        )
        Workers[Id] = W
        val ScriptsOk = File(DataRoot, "vendor/roblox-player-scripts-751/provenance.json").isFile
        val BytecodeOk = File(DataRoot, "vendor/roblox-player-scripts-751/bytecode-v6").isDirectory
        appendLog(
            Id,
            "notice",
            "Started join place=$PlaceId device=$Device proxy=${Proxy?.Enabled == true} " +
                "data_root=${DataRoot.absolutePath} scripts=$ScriptsOk bytecode=$BytecodeOk",
        )
        if (!ScriptsOk || !BytecodeOk) {
            appendLog(Id, "error", "ROVE_DATA_ROOT incomplete — PlayerScripts missing; reinstall the APK")
        }
        Notify()

        IoPool.execute { pumpStdout(W) }
        IoPool.execute { pumpStderr(W) }
        IoPool.execute { waitForExit(W) }
        WatchPool.schedule({
            if (!W.Ended && !W.Process.isAlive) Notify()
        }, 1500, TimeUnit.MILLISECONDS)

        return Id
    }

    fun Execute(Ids: List<Int>, Source: String): JSONArray {
        val Out = JSONArray()
        for (Id in Ids) {
            val W = Workers[Id]
            if (W == null || W.Ended) {
                Out.put(JSONObject().put("id", Id).put("state", "ended"))
                continue
            }
            try {
                synchronized(W.Stdin) {
                    W.Stdin.write(JSONObject().put("op", "execute").put("source", Source).toString())
                    W.Stdin.write("\n")
                    W.Stdin.flush()
                }
                Out.put(JSONObject().put("id", Id).put("state", "queued"))
            } catch (E: Exception) {
                Out.put(JSONObject().put("id", Id).put("state", "error").put("error", E.message))
            }
        }
        return Out
    }

    fun Stop(Ids: List<Int>?) {
        val Targets = if (Ids == null) Workers.keys.toList() else Ids
        for (Id in Targets) {
            val W = Workers[Id] ?: continue
            try {
                synchronized(W.Stdin) {
                    W.Stdin.write("""{"op":"leave"}""" + "\n")
                    W.Stdin.flush()
                }
            } catch (_: Exception) {}
            try {
                if (!W.Process.waitFor(2, TimeUnit.SECONDS)) W.Process.destroyForcibly()
            } catch (_: Exception) {
                W.Process.destroyForcibly()
            }
            if (!W.Ended) {
                W.Ended = true
                W.EndedAt = System.currentTimeMillis()
                W.EndReason = "Stopped"
                appendLog(Id, "notice", "Stopped")
            }
        }
        Notify()
    }

    fun ListInstances(): JSONArray {
        val Arr = JSONArray()
        for (W in Workers.values) {
            if (!W.Ended && !W.Process.isAlive) {
                val Code = try { W.Process.exitValue() } catch (_: Exception) { null }
                MarkEnded(W, Code, if (Code != null && Code != 0) "Worker exited with code $Code" else "Worker exited")
            }
        }
        for (W in Workers.values) {
            Arr.put(
                JSONObject()
                    .put("id", W.Id)
                    .put("account_id", W.ProfileId)
                    .put("label", W.Label)
                    .put("sandbox", false)
                    .put("user_name", W.UserName)
                    .put("display_name", W.DisplayName)
                    .put("user_id", W.UserId)
                    .put("place_id", W.PlaceId)
                    .put("job_id", W.JobId ?: JSONObject.NULL)
                    .put("private", false)
                    .put("game_name", W.GameName.ifBlank { "place ${W.PlaceId}" })
                    .put("phase", when {
                        W.Ended -> if (W.Failed) "error" else "ended"
                        else -> W.Phase.ifBlank { "starting" }
                    })
                    .put("status", when {
                        W.Ended && W.Failed -> "failed"
                        W.Ended -> "ended"
                        W.LuauReady || W.Phase == "connected" || W.Phase == "playing" -> "running"
                        else -> W.Phase.ifBlank { "starting" }
                    })
                    .put("luau_ready", W.LuauReady)
                    .put("load_stage", W.LoadStage ?: JSONObject.NULL)
                    .put("rss", W.Rss).put("peak", W.PeakRss).put("cpu", 0)
                    .put("rtt_ms", JSONObject.NULL).put("active_jobs", 0)
                    .put("started_at", W.StartedAt)
                    .put("connected_at", W.ConnectedAt ?: JSONObject.NULL)
                    .put("ended_at", W.EndedAt ?: JSONObject.NULL)
                    .put("end_reason", W.EndReason ?: JSONObject.NULL)
                    .put("failed", W.Failed)
                    .put("rejoin_at", JSONObject.NULL).put("generation", 1).put("pending", 0)
                    .put("ram", JSONArray()),
            )
        }
        return Arr
    }

    fun DrainLogs(): JSONArray {
        val Arr = JSONArray()
        val Snapshot = PendingLogs.toList()
        PendingLogs.removeAll(Snapshot.toSet())
        Snapshot.forEach { Arr.put(it) }
        return Arr
    }

    private fun waitForExit(W: Worker) {
        try {
            val Code = W.Process.waitFor()
            MarkEnded(
                W,
                Code,
                if (Code == 0) "Session finished" else "Worker exited with code $Code",
            )
            Notify()
        } catch (E: Exception) {
            MarkEnded(W, null, "Worker wait failed: ${E.message}")
            Notify()
        }
    }

    private fun MarkEnded(W: Worker, Code: Int?, Reason: String) {
        if (W.Ended) return
        W.Ended = true
        W.ExitCode = Code
        W.EndedAt = System.currentTimeMillis()
        W.EndReason = Reason
        if (Code != null && Code != 0) W.Failed = true
        appendLog(W.Id, if (W.Failed) "error" else "notice", Reason)
    }

    private fun pumpStdout(W: Worker) {
        try {
            BufferedReader(InputStreamReader(W.Process.inputStream, Charsets.UTF_8)).use { Reader ->
                while (true) {
                    val Line = Reader.readLine() ?: break
                    handleWorkerLine(W, Line)
                }
            }
        } catch (_: Exception) {}
        Notify()
    }

    private fun pumpStderr(W: Worker) {
        try {
            BufferedReader(InputStreamReader(W.Process.errorStream, Charsets.UTF_8)).use { Reader ->
                while (true) {
                    val Line = Reader.readLine() ?: break
                    if (Line.isNotBlank()) appendLog(W.Id, "warn", Line.take(800))
                }
            }
        } catch (_: Exception) {}
        Notify()
    }

    private fun handleWorkerLine(W: Worker, Line: String) {
        if (Line.isBlank()) return
        try {
            val J = JSONObject(Line)
            val Kind = J.optString("kind", J.optString("op", ""))
            when (Kind) {
                "notice", "log" -> {
                    val Msg = J.optString("message", J.optString("text", ""))
                    if (Msg.isNotBlank()) appendLog(W.Id, J.optString("level", "notice"), Msg)
                }
                "joined" -> {
                    if (J.has("place_id")) W.PlaceId = J.optLong("place_id", W.PlaceId)
                    val Job = J.optString("job_id", "")
                    if (Job.isNotBlank() && Job != "null") W.JobId = Job
                    W.Phase = "connecting"
                    appendLog(W.Id, "notice", "Joined place=${W.PlaceId} job=${W.JobId ?: "-"}")
                    Notify()
                }
                "telemetry" -> {
                    val Data = J.optJSONObject("data") ?: J
                    ApplyTelemetry(W, Data)
                }
                "finished", "ended" -> {
                    val Report = J.optJSONObject("report") ?: J
                    val Ok = if (Report.has("ok")) Report.optBoolean("ok") else true
                    val Stage = Report.optString("stage", if (Ok) "ended" else "error")
                    var Err = Report.optString("error", Report.optString("message", ""))
                    val Live = Report.optJSONObject("live_session")
                    if (Live != null) {
                        if (Err.isBlank()) Err = Live.optString("error", Live.optString("stage", ""))
                        val Close = Live.optJSONObject("close") ?: Live.opt("close_kind")
                        if (Close != null) appendLog(W.Id, "warn", "transport close: $Close")
                        val FailMeta = Live.optJSONObject("receive_failure")
                            ?: Live.optJSONObject("failure")
                        if (FailMeta != null) appendLog(W.Id, "warn", "receive_failure: $FailMeta")
                    }
                    // Transport failures often appear only as the static error string.
                    if (Err.contains("reliable-frame") || Err.contains("stream")) {
                        val Extra = listOf(
                            Report.optString("stage", ""),
                            Report.opt("connect_http_status")?.toString() ?: "",
                            Report.optString("close_kind", ""),
                        ).filter { it.isNotBlank() }.joinToString(" ")
                        if (Extra.isNotBlank()) Err = "$Err ($Extra)"
                    }
                    if (Report.optBoolean("luau_ready") || Report.optBoolean("player_spawned") || Stage == "receive_duration_complete") {
                        W.LuauReady = true
                        if (W.ConnectedAt == null) W.ConnectedAt = System.currentTimeMillis()
                    }
                    val Detail = Err.ifBlank { Stage.ifBlank { "Join finished with error" } }
                    if (!Ok) {
                        appendLog(W.Id, "error", Detail)
                        MarkEnded(W, 1, Detail)
                    } else {
                        MarkEnded(W, 0, Stage.ifBlank { "Session finished" })
                    }
                    Notify()
                }
                "error" -> {
                    val Msg = J.optString("message", J.optString("error", "Worker error"))
                    appendLog(W.Id, "error", Msg)
                    MarkEnded(W, 1, Msg)
                    Notify()
                }
                "ready", "luau_ready" -> {
                    W.LuauReady = true
                    W.Phase = "connected"
                    if (W.ConnectedAt == null) W.ConnectedAt = System.currentTimeMillis()
                    appendLog(W.Id, "notice", "Connected / Luau ready")
                    Notify()
                }
                else -> {
                    if (J.has("phase") || J.has("luau_ready") || J.has("sampled_rss_bytes") || J.has("rss")) {
                        ApplyTelemetry(W, J)
                    } else if (J.has("ok") && !J.optBoolean("ok")) {
                        val Err = J.optString("error", J.optString("message", "Join failed"))
                        appendLog(W.Id, "error", Err)
                        MarkEnded(W, 1, Err)
                        Notify()
                    } else {
                        val Msg = J.optString("message", J.optString("text", ""))
                        if (Msg.isNotBlank()) appendLog(W.Id, J.optString("level", "print"), Msg)
                        if (J.optBoolean("luau_ready") || J.optString("phase") == "playing") {
                            W.LuauReady = true
                            W.Phase = "connected"
                            if (W.ConnectedAt == null) W.ConnectedAt = System.currentTimeMillis()
                            Notify()
                        }
                    }
                }
            }
        } catch (_: Exception) {
            appendLog(W.Id, "print", Line.take(400))
        }
    }

    private fun ApplyTelemetry(W: Worker, Data: JSONObject) {
        val Phase = Data.optString("phase", "")
        if (Phase.isNotBlank()) {
            W.Phase = Phase
            if (Phase == "connected" || Phase == "playing") {
                W.LuauReady = true
                if (W.ConnectedAt == null) W.ConnectedAt = System.currentTimeMillis()
            }
        }
        if (Data.optBoolean("luau_ready")) {
            W.LuauReady = true
            if (W.Phase in listOf("starting", "joining", "connecting", "allocating", "authenticating", "")) {
                W.Phase = "connected"
            }
            if (W.ConnectedAt == null) W.ConnectedAt = System.currentTimeMillis()
        }
        val Job = Data.optString("job_id", "")
        if (Job.isNotBlank() && Job != "null") W.JobId = Job
        if (Data.has("place_id")) {
            val Pid = Data.optLong("place_id", 0)
            if (Pid > 0) W.PlaceId = Pid
        }
        val Load = Data.optString("load_stage", "")
        if (Load.isNotBlank()) W.LoadStage = Load
        val Rss = when {
            Data.has("sampled_rss_bytes") -> Data.optLong("sampled_rss_bytes", 0)
            Data.has("rss") -> Data.optLong("rss", 0)
            else -> 0L
        }
        if (Rss > 0) {
            W.Rss = Rss
            if (Rss > W.PeakRss) W.PeakRss = Rss
        }
        val Peak = Data.optLong("peak_sampled_rss_bytes", 0)
        if (Peak > W.PeakRss) W.PeakRss = Peak
        Notify()
    }

    private fun appendLog(InstanceId: Int, Level: String, Text: String) {
        PendingLogs.add(
            JSONObject()
                .put("seq", LogSeq.getAndIncrement())
                .put("instance", InstanceId)
                .put("ts", System.currentTimeMillis())
                .put("level", Level)
                .put("text", Text),
        )
        Log.i(Tag, "#$InstanceId $Level $Text")
        Notify()
    }

    private fun Notify() {
        try { OnChange?.invoke() } catch (_: Exception) {}
    }

    private fun ForceOwnerOnlyDir(Dir: File) {
        try {
            Os.chmod(Dir.absolutePath, 448) // 0700
        } catch (_: Exception) {
            Dir.setReadable(true, true)
            Dir.setWritable(true, true)
            Dir.setExecutable(true, true)
        }
        // Also force parent filesDir if somehow group-writable
        try {
            Os.chmod(AppCtx.filesDir.absolutePath, 448)
        } catch (_: Exception) {}
    }

    private fun ForceOwnerOnlyFile(F: File) {
        try {
            Os.chmod(F.absolutePath, 384) // 0600
        } catch (_: Exception) {
            F.setReadable(true, true)
            F.setWritable(true, true)
            F.setExecutable(false, false)
        }
    }


    /**
     * Extract assets/rove-data into filesDir once (or when incomplete) and return
     * the directory that contains vendor/roblox-player-scripts-751.
     * Matches desktop ROVE_DATA_ROOT layout used by runtime_sources::data_root().
     */
    private fun EnsureRoveDataRoot(): File {
        val Root = File(AppCtx.filesDir, "rove-data")
        val Marker = File(Root, "vendor/roblox-player-scripts-751/provenance.json")
        val Bytecode = File(Root, "vendor/roblox-player-scripts-751/bytecode-v6")
        val Manifest = File(Root, "vendor/roblox-player-scripts-751/bytecode-v6-manifest.json")
        val Complete = Marker.isFile && Marker.length() > 0
            && Manifest.isFile
            && Bytecode.isDirectory
            && (Bytecode.list()?.size ?: 0) > 0
        if (Complete) {
            return Root
        }
        try {
            if (Root.exists()) Root.deleteRecursively()
            Root.mkdirs()
            CopyAssetDir("rove-data", Root)
            val Ok = Marker.isFile && Bytecode.isDirectory
            if (!Ok) {
                Log.e(Tag, "ROVE_DATA_ROOT incomplete after extract: ${Root.absolutePath}")
            } else {
                Log.i(
                    Tag,
                    "ROVE_DATA_ROOT ready at ${Root.absolutePath} " +
                        "bytecode_entries=${Bytecode.list()?.size ?: 0}",
                )
            }
        } catch (E: Exception) {
            Log.e(Tag, "Failed to extract ROVE_DATA_ROOT: ${E.message}", E)
        }
        return Root
    }

    private fun CopyAssetDir(AssetPath: String, DestDir: File) {
        val Am = AppCtx.assets
        val Entries = try {
            Am.list(AssetPath)
        } catch (_: Exception) {
            null
        }
        if (Entries == null || Entries.isEmpty()) {
            DestDir.parentFile?.mkdirs()
            try {
                Am.open(AssetPath).use { In ->
                    DestDir.outputStream().use { Out -> In.copyTo(Out) }
                }
            } catch (E: Exception) {
                Log.w(Tag, "skip asset $AssetPath: ${E.message}")
            }
            return
        }
        DestDir.mkdirs()
        for (Name in Entries) {
            val ChildAsset = if (AssetPath.isEmpty()) Name else "$AssetPath/$Name"
            val ChildDest = File(DestDir, Name)
            val Sub = try { Am.list(ChildAsset) } catch (_: Exception) { null }
            if (Sub != null && Sub.isNotEmpty()) {
                CopyAssetDir(ChildAsset, ChildDest)
            } else {
                ChildDest.parentFile?.mkdirs()
                Am.open(ChildAsset).use { In ->
                    ChildDest.outputStream().use { Out -> In.copyTo(Out) }
                }
            }
        }
    }

    companion object {
        private const val Tag = "SessionWorker"
    }
}

private fun ProxyConfig.ToHandoffJson(): String {
    return JSONObject()
        .put("Enabled", Enabled)
        .put("Protocol", Protocol.AsWire())
        .put("Host", Host)
        .put("Port", Port)
        .put("Username", Username)
        .put("Password", Password)
        .put("Path", Path)
        .put("RemoteDns", RemoteDns)
        .toString()
}
