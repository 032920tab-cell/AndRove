package android.rove.net

import android.rove.model.ProxyConfig
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import org.json.JSONArray
import org.json.JSONObject

/**
 * Real Roblox web API. Every request for a profile uses that profile's proxy
 * (if enabled) and device User-Agent. Cookie traffic never bypasses the proxy.
 */
class RobloxApi {
    private val JsonType = "application/json; charset=utf-8".toMediaType()

    private fun Client(Proxy: ProxyConfig?, Device: String?): OkHttpClient {
        return ProfileHttpClient.Build(Proxy).newBuilder()
            .addInterceptor { Chain ->
                val Req = Chain.request().newBuilder()
                    .header("User-Agent", UserAgent.ForDevice(Device))
                    .header("Accept", "application/json")
                    .build()
                Chain.proceed(Req)
            }
            .followRedirects(true)
            .followSslRedirects(true)
            .build()
    }

    private fun CookieHeader(Cookie: String): String {
        val C = Cookie.trim()
        return if (C.startsWith(".ROBLOSECURITY=", ignoreCase = true)) C
        else ".ROBLOSECURITY=$C"
    }

    private fun CleanCookie(Raw: String): String {
        var T = Raw.trim().trim('"')
        val Idx = T.indexOf(".ROBLOSECURITY=", ignoreCase = true)
        if (Idx >= 0) T = T.substring(Idx + ".ROBLOSECURITY=".length)
        val Semi = T.indexOf(';')
        if (Semi >= 0) T = T.substring(0, Semi)
        return T.trim()
    }

    /** Safe long from JSON — never throws on null / JSONObject.NULL / string. */
    private fun JsonLong(Obj: JSONObject?, vararg Keys: String): Long? {
        if (Obj == null) return null
        for (Key in Keys) {
            if (!Obj.has(Key) || Obj.isNull(Key)) continue
            val V = Obj.opt(Key) ?: continue
            when (V) {
                is Number -> return V.toLong()
                is String -> V.toLongOrNull()?.let { return it }
            }
        }
        return null
    }

    data class AuthUser(val UserId: Long, val Name: String, val DisplayName: String)

    fun Authenticated(CookieRaw: String, Proxy: ProxyConfig?, Device: String?): AuthUser {
        val Cookie = CleanCookie(CookieRaw)
        if (Cookie.length < 80) throw IllegalArgumentException("That doesn't look like a .ROBLOSECURITY cookie")
        val Client = Client(Proxy, Device)
        val Req = Request.Builder()
            .url("https://users.roblox.com/v1/users/authenticated")
            .header("Cookie", CookieHeader(Cookie))
            .get()
            .build()
        Client.newCall(Req).execute().use { Resp ->
            val Body = Resp.body?.string().orEmpty()
            if (Resp.code == 401 || Resp.code == 403) {
                throw IllegalArgumentException("Roblox rejected this cookie (expired or invalid)")
            }
            if (!Resp.isSuccessful) {
                throw IllegalArgumentException("Roblox auth failed HTTP ${Resp.code}: ${Body.take(200)}")
            }
            val J = JSONObject(Body)
            return AuthUser(
                UserId = JsonLong(J, "id") ?: throw IllegalArgumentException("auth response missing id"),
                Name = J.optString("name"),
                DisplayName = J.optString("displayName", J.optString("name")),
            )
        }
    }

    fun Robux(CookieRaw: String, UserId: Long, Proxy: ProxyConfig?, Device: String?): Long? {
        return try {
            val Cookie = CleanCookie(CookieRaw)
            val Client = Client(Proxy, Device)
            val Req = Request.Builder()
                .url("https://economy.roblox.com/v1/users/$UserId/currency")
                .header("Cookie", CookieHeader(Cookie))
                .get()
                .build()
            Client.newCall(Req).execute().use { Resp ->
                if (!Resp.isSuccessful) return null
                JsonLong(JSONObject(Resp.body?.string().orEmpty()), "robux")
            }
        } catch (_: Exception) {
            null
        }
    }

    fun SearchGames(Query: String, Proxy: ProxyConfig?, Device: String?): JSONArray {
        val Client = Client(Proxy, Device)
        // Place ID direct lookup
        Query.trim().toLongOrNull()?.let { PlaceId ->
            return try {
                JSONArray().put(GameDetails(PlaceId, Proxy, Device).also { D ->
                    // Shape as search card
                    D.put("players", D.opt("playing") ?: JSONObject.NULL)
                })
            } catch (_: Exception) {
                JSONArray()
            }
        }
        val Q = java.net.URLEncoder.encode(Query.ifBlank { "a" }, Charsets.UTF_8.name())
        // Primary catalog
        val Urls = listOf(
            "https://games.roblox.com/v1/games/list?model.keyword=$Q&model.maxRows=30",
            "https://apis.roblox.com/search-api/omni-search?searchQuery=$Q&pageToken=&sessionId=androver&pageType=all",
        )
        for (Url in Urls) {
            try {
                val Req = Request.Builder().url(Url).get().build()
                Client.newCall(Req).execute().use { Resp ->
                    val Body = Resp.body?.string().orEmpty()
                    if (!Resp.isSuccessful) return@use
                    val J = JSONObject(Body)
                    val Games = J.optJSONArray("games") ?: return@use
                    val Out = JSONArray()
                    for (I in 0 until Games.length()) {
                        val G = Games.optJSONObject(I) ?: continue
                        val PlaceId = JsonLong(G, "placeId", "rootPlaceId", "place_id") ?: continue
                        val UniverseId = JsonLong(G, "universeId", "universe_id", "id")
                        Out.put(
                            JSONObject()
                                .put("place_id", PlaceId)
                                .put("universe_id", UniverseId ?: JSONObject.NULL)
                                .put("name", G.optString("name"))
                                .put("creator", G.optJSONObject("creator")?.optString("name")
                                    ?: G.optString("creatorName", ""))
                                .put("verified", G.optJSONObject("creator")?.optBoolean("hasVerifiedBadge") == true)
                                .put("players", JsonLong(G, "playerCount", "playing") ?: 0L)
                                .put("approval", JSONObject.NULL)
                                .put("icon", JSONObject.NULL),
                        )
                    }
                    if (Out.length() > 0) return Out
                }
            } catch (_: Exception) {
                // try next URL
            }
        }
        return JSONArray()
    }

    /**
     * Resolve place → full GameDetails for the Play page.
     * Never throws "null cannot be converted to long" — null fields become JSON null / 0.
     */
    fun GameDetails(PlaceId: Long, Proxy: ProxyConfig?, Device: String?): JSONObject {
        if (PlaceId <= 0L) throw IllegalArgumentException("Invalid place id")
        val Client = Client(Proxy, Device)

        var UniverseId: Long? = null
        // 1) universes API
        try {
            val UniReq = Request.Builder()
                .url("https://apis.roblox.com/universes/v1/places/$PlaceId/universe")
                .get()
                .build()
            Client.newCall(UniReq).execute().use { Resp ->
                val Body = Resp.body?.string().orEmpty()
                if (Resp.isSuccessful && Body.isNotBlank()) {
                    UniverseId = JsonLong(JSONObject(Body), "universeId", "universe_id", "id")
                }
            }
        } catch (_: Exception) {
            // fall through
        }

        // 2) games details by universe if known
        var Game: JSONObject? = null
        if (UniverseId != null && UniverseId!! > 0L) {
            try {
                val DetReq = Request.Builder()
                    .url("https://games.roblox.com/v1/games?universeIds=$UniverseId")
                    .get()
                    .build()
                Client.newCall(DetReq).execute().use { Resp ->
                    val Body = Resp.body?.string().orEmpty()
                    if (Resp.isSuccessful) {
                        val Arr = JSONObject(Body).optJSONArray("data")
                        Game = Arr?.optJSONObject(0)
                        if (Game != null) {
                            JsonLong(Game, "id", "universeId")?.let { UniverseId = it }
                        }
                    }
                }
            } catch (_: Exception) {
            }
        }

        // 3) Fallback: root place via games API search-style not available; synthesize minimal card
        val G = Game
        val Name = G?.optString("name")?.takeIf { it.isNotBlank() } ?: "Place $PlaceId"
        val Description = G?.optString("description") ?: ""
        val Creator = G?.optJSONObject("creator")?.optString("name") ?: "Roblox"
        val Playing = JsonLong(G, "playing") ?: 0L
        val Visits = JsonLong(G, "visits") ?: 0L
        val MaxPlayers = JsonLong(G, "maxPlayers", "max_players") ?: 0L
        val Favorites = JsonLong(G, "favoritedCount", "favorites") ?: 0L
        val Genre = G?.optString("genre") ?: ""
        val Updated = G?.optString("updated") ?: ""
        val RootPlace = JsonLong(G, "rootPlaceId", "root_place_id") ?: PlaceId
        val Uni = UniverseId ?: 0L

        return JSONObject()
            .put("place_id", RootPlace)
            .put("universe_id", if (Uni > 0L) Uni else JSONObject.NULL)
            .put("name", Name)
            .put("description", Description)
            .put("creator", Creator)
            .put("verified", false)
            .put("playing", Playing)
            .put("visits", Visits)
            .put("max_players", MaxPlayers)
            .put("favorites", Favorites)
            .put("approval", JSONObject.NULL)
            .put("genre", Genre)
            .put("updated", Updated)
            .put("icon", JSONObject.NULL)
            .put("thumbnail", JSONObject.NULL)
    }
}
