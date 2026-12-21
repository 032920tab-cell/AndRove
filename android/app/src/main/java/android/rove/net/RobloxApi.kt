package android.rove.net

import android.rove.model.ProxyConfig
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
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

    data class AuthUser(val UserId: Long, val Name: String, val DisplayName: String)

    /** Validate .ROBLOSECURITY against users.roblox.com — real network call. */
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
                UserId = J.getLong("id"),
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
                JSONObject(Resp.body?.string().orEmpty()).optLong("robux")
            }
        } catch (_: Exception) {
            null
        }
    }

    fun SearchGames(Query: String, Proxy: ProxyConfig?, Device: String?): JSONArray {
        val Client = Client(Proxy, Device)
        val Q = java.net.URLEncoder.encode(Query.ifBlank { "a" }, Charsets.UTF_8.name())
        // Public catalog search
        val Url =
            "https://games.roblox.com/v1/games/list?model.keyword=$Q&model.maxRows=30"
        val Req = Request.Builder().url(Url).get().build()
        Client.newCall(Req).execute().use { Resp ->
            val Body = Resp.body?.string().orEmpty()
            if (!Resp.isSuccessful) return JSONArray()
            val J = JSONObject(Body)
            val Games = J.optJSONArray("games") ?: return JSONArray()
            val Out = JSONArray()
            for (I in 0 until Games.length()) {
                val G = Games.getJSONObject(I)
                Out.put(
                    JSONObject()
                        .put("place_id", G.optLong("placeId"))
                        .put("universe_id", G.optLong("universeId"))
                        .put("name", G.optString("name"))
                        .put("creator", G.optJSONObject("creator")?.optString("name") ?: "")
                        .put("verified", G.optJSONObject("creator")?.optBoolean("hasVerifiedBadge") == true)
                        .put("players", G.optLong("playerCount"))
                        .put("approval", JSONObject.NULL)
                        .put("icon", JSONObject.NULL),
                )
            }
            return Out
        }
    }

    fun GameDetails(PlaceId: Long, Proxy: ProxyConfig?, Device: String?): JSONObject {
        val Client = Client(Proxy, Device)
        // universe id
        val UniReq = Request.Builder()
            .url("https://apis.roblox.com/universes/v1/places/$PlaceId/universe")
            .get()
            .build()
        val UniverseId = Client.newCall(UniReq).execute().use { Resp ->
            if (!Resp.isSuccessful) throw IllegalArgumentException("Place not found")
            JSONObject(Resp.body?.string().orEmpty()).getLong("universeId")
        }
        val DetReq = Request.Builder()
            .url("https://games.roblox.com/v1/games?universeIds=$UniverseId")
            .get()
            .build()
        return Client.newCall(DetReq).execute().use { Resp ->
            val Arr = JSONObject(Resp.body?.string().orEmpty()).optJSONArray("data")
            val G = Arr?.optJSONObject(0) ?: throw IllegalArgumentException("No game data")
            JSONObject()
                .put("place_id", PlaceId)
                .put("universe_id", UniverseId)
                .put("name", G.optString("name"))
                .put("description", G.optString("description"))
                .put("creator", G.optJSONObject("creator")?.optString("name") ?: "")
                .put("verified", false)
                .put("playing", G.optLong("playing"))
                .put("visits", G.optLong("visits"))
                .put("max_players", G.optLong("maxPlayers"))
                .put("favorites", G.optLong("favoritedCount"))
                .put("approval", JSONObject.NULL)
                .put("genre", G.optString("genre", ""))
                .put("updated", G.optString("updated", ""))
                .put("icon", JSONObject.NULL)
                .put("thumbnail", JSONObject.NULL)
        }
    }
}
