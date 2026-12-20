package android.rove.net

import okhttp3.Authenticator
import okhttp3.Credentials
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.Route
import android.rove.model.ProxyConfig
import android.rove.model.ProxyProtocol
import java.net.InetSocketAddress
import java.net.Proxy
import java.util.concurrent.TimeUnit

/**
 * Builds an OkHttp client that is hard-bound to a profile's proxy.
 * When [ProxyConfig.Enabled] is true, every request goes through that proxy;
 * there is no direct fallback. Different profiles get different clients, so
 * parallel sessions never share proxy settings.
 */
object ProfileHttpClient {
    fun Build(Proxy: ProxyConfig?): OkHttpClient {
        val Builder = OkHttpClient.Builder()
            .connectTimeout(20, TimeUnit.SECONDS)
            .readTimeout(30, TimeUnit.SECONDS)
            .writeTimeout(30, TimeUnit.SECONDS)
            .followRedirects(false)
            .followSslRedirects(false)

        if (Proxy != null && Proxy.Enabled) {
            Proxy.Validate()
            val JavaProxyType = when (Proxy.Protocol) {
                ProxyProtocol.Socks5, ProxyProtocol.Socks4 -> Proxy.Type.SOCKS
                ProxyProtocol.Http, ProxyProtocol.Https -> Proxy.Type.HTTP
            }
            val Address = InetSocketAddress(Proxy.Host.trim(), Proxy.Port)
            Builder.proxy(Proxy(JavaProxyType, Address))
            if (Proxy.Username.isNotEmpty()) {
                val Credential = Credentials.basic(Proxy.Username, Proxy.Password)
                Builder.proxyAuthenticator(object : Authenticator {
                    override fun authenticate(Route: Route?, Response: Response): Request? {
                        if (Response.request.header("Proxy-Authorization") != null) return null
                        return Response.request.newBuilder()
                            .header("Proxy-Authorization", Credential)
                            .build()
                    }
                })
            }
            // No direct route: if the proxy is down, the call fails.
            Builder.proxySelector(FixedProxySelector(JavaProxyType, Address))
        } else {
            Builder.proxy(Proxy.NO_PROXY)
        }
        return Builder.build()
    }
}

/** Always returns the configured proxy; never a direct address. */
private class FixedProxySelector(
    private val Type: Proxy.Type,
    private val Address: InetSocketAddress,
) : java.net.ProxySelector() {
    override fun select(Uri: java.net.URI?): List<Proxy> {
        return listOf(Proxy(Type, Address))
    }

    override fun connectFailed(Uri: java.net.URI?, Address: java.net.SocketAddress?, IOException: java.io.IOException?) {
        // Fail closed — caller sees the connection error; no silent direct retry.
    }
}
