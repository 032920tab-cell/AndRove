package android.rove.model

import com.google.gson.annotations.SerializedName

enum class ProxyProtocol {
    @SerializedName("http") Http,
    @SerializedName("https") Https,
    @SerializedName("socks5") Socks5,
    @SerializedName("socks4") Socks4;

    fun AsWire(): String = when (this) {
        Http -> "http"
        Https -> "https"
        Socks5 -> "socks5"
        Socks4 -> "socks4"
    }

    companion object {
        fun FromWire(Value: String?): ProxyProtocol = when (Value?.lowercase()) {
            "https" -> Https
            "socks5", "socks" -> Socks5
            "socks4" -> Socks4
            else -> Http
        }
    }
}

/**
 * Per-profile proxy. When [Enabled] is true, every network byte of this
 * profile must leave only through this proxy. Other profiles are isolated.
 */
data class ProxyConfig(
    @SerializedName("Enabled") val Enabled: Boolean = false,
    @SerializedName("Protocol") val Protocol: ProxyProtocol = ProxyProtocol.Http,
    @SerializedName("Host") val Host: String = "",
    @SerializedName("Port") val Port: Int = 0,
    @SerializedName("Username") val Username: String = "",
    @SerializedName("Password") val Password: String = "",
    @SerializedName("Path") val Path: String = "",
    @SerializedName("RemoteDns") val RemoteDns: Boolean = true,
    @SerializedName("Bypass") val Bypass: List<String> = emptyList(),
) {
    fun Validate() {
        if (!Enabled) return
        require(Host.isNotBlank()) { "Proxy host is required when the proxy is enabled" }
        require(Host.length <= 253 && !Host.any { it.isWhitespace() }) { "Proxy host is invalid" }
        require(Port in 1..65535) { "Proxy port must be between 1 and 65535" }
        require(Username.length <= 256 && Password.length <= 256) { "Proxy credentials are too long" }
        require(Path.length <= 512) { "Proxy path is too long" }
    }

    /** URL for OkHttp / system proxy, e.g. socks5://user:pass@1.2.3.4:1080 */
    fun ToUrl(): String {
        Validate()
        require(Enabled) { "Proxy is not enabled" }
        val Auth = if (Username.isEmpty()) "" else {
            val User = PercentEncode(Username)
            val Pass = PercentEncode(Password)
            "$User:$Pass@"
        }
        val PathPart = when {
            Path.isEmpty() -> ""
            Path.startsWith("/") -> Path
            else -> "/$Path"
        }
        return "${Protocol.AsWire()}://$Auth${Host.trim()}:$Port$PathPart"
    }

    fun PublicView(): ProxyConfigView = ProxyConfigView(
        Enabled = Enabled,
        Protocol = Protocol,
        Host = Host,
        Port = Port,
        Username = Username,
        HasPassword = Password.isNotEmpty(),
        Path = Path,
        RemoteDns = RemoteDns,
        Bypass = Bypass,
    )

    companion object {
        fun PercentEncode(Input: String): String {
            val Out = StringBuilder(Input.length)
            for (Byte in Input.toByteArray(Charsets.UTF_8)) {
                val B = Byte.toInt() and 0xFF
                when (B.toChar()) {
                    in 'A'..'Z', in 'a'..'z', in '0'..'9', '-', '_', '.', '~' -> Out.append(B.toChar())
                    else -> Out.append("%").append(B.toString(16).uppercase().padStart(2, '0'))
                }
            }
            return Out.toString()
        }
    }
}

data class ProxyConfigView(
    val Enabled: Boolean,
    val Protocol: ProxyProtocol,
    val Host: String,
    val Port: Int,
    val Username: String,
    val HasPassword: Boolean,
    val Path: String,
    val RemoteDns: Boolean,
    val Bypass: List<String>,
)
