package android.rove.model

import com.google.gson.annotations.SerializedName
import java.util.UUID

data class Profile(
    @SerializedName("id") val Id: String = UUID.randomUUID().toString().replace("-", ""),
    @SerializedName("user_id") val UserId: Long = 0,
    @SerializedName("name") val Name: String = "",
    @SerializedName("display_name") val DisplayName: String = "",
    @SerializedName("alias") val Alias: String = "",
    @SerializedName("note") val Note: String = "",
    @SerializedName("cookie") val Cookie: String = "",
    @SerializedName("proxy") val Proxy: ProxyConfig? = null,
    /** windows | macos | android | ios — drives Roblox User-Agent. */
    @SerializedName("device") val Device: String = "macos",
    @SerializedName("status") val Status: String = "unchecked",
) {
    fun Label(): String = if (Alias.isNotBlank()) Alias else DisplayName.ifBlank { Name }.ifBlank { "Profile" }
}
