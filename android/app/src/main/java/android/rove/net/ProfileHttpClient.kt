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
import java.net.Proxy as JavaProxy
import java.util.concurrent.TimeUnit

/**
 * Builds an OkHttp client hard-bound to a profile's proxy.
 * When enabled, every request goes through that proxy with no direct fallback.
 */
object ProfileHttpClient {
    fun Build(Config: ProxyConfig?): OkHttpClient {
        val Builder = OkHttpClient.Builder()
            .connectTimeout(20, TimeUnit.SECONDS)
            .readTimeout(30, TimeUnit.SECONDS)
            .writeTimeout(30, TimeUnit.SECONDS)
            .followRedirects(false)
            .followSslRedirects(false)

        if (Config != null && Config.Enabled) {
            Config.Validate()
            val ProxyType = when (Config.Protocol) {
                ProxyProtocol.Socks5, ProxyProtocol.Socks4 -> JavaProxy.Type.SOCKS
                ProxyProtocol.Http, ProxyProtocol.Https -> JavaProxy.Type.HTTP
            }
            val Address = InetSocketAddress(Config.Host.trim(), Config.Port)
            Builder.proxy(JavaProxy(ProxyType, Address))
            if (Config.Username.isNotEmpty()) {
                val Credential = Credentials.basic(Config.Username, Config.Password)
                Builder.proxyAuthenticator(object : Authenticator {
                    override fun authenticate(route: Route?, response: Response): Request? {
                        if (response.request.header("Proxy-Authorization") != null) return null
                        return response.request.newBuilder()
                            .header("Proxy-Authorization", Credential)
                            .build()
                    }
                })
            }
            Builder.proxySelector(FixedProxySelector(ProxyType, Address))
        } else {
            Builder.proxy(JavaProxy.NO_PROXY)
        }
        return Builder.build()
    }
}

private class FixedProxySelector(
    private val ProxyType: JavaProxy.Type,
    private val Address: InetSocketAddress,
) : java.net.ProxySelector() {
    override fun select(uri: java.net.URI?): List<JavaProxy> {
        return listOf(JavaProxy(ProxyType, Address))
    }

    override fun connectFailed(uri: java.net.URI?, sa: java.net.SocketAddress?, ioe: java.io.IOException?) {
        // Leave failure to the caller; never fall back to a direct route.
    }
}
