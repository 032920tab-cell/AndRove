package android.rove

import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import android.rove.model.ProxyConfig
import android.rove.model.ProxyProtocol

class ProxyConfigTest {
    @Test
    fun UrlWithAuth() {
        val Config = ProxyConfig(
            Enabled = true,
            Protocol = ProxyProtocol.Socks5,
            Host = "10.0.0.1",
            Port = 1080,
            Username = "user",
            Password = "p@ss",
        )
        val Url = Config.ToUrl()
        assertTrue(Url.startsWith("socks5://user:"))
        assertTrue(Url.contains("10.0.0.1:1080"))
    }

    @Test
    fun DisabledSkipsValidation() {
        val Config = ProxyConfig()
        Config.Validate()
        assertThrows(IllegalArgumentException::class.java) { Config.ToUrl() }
    }

    @Test
    fun EnabledRequiresHostAndPort() {
        val Config = ProxyConfig(Enabled = true, Port = 8080)
        assertThrows(IllegalArgumentException::class.java) { Config.Validate() }
        val Ok = Config.copy(Host = "proxy.example")
        Ok.Validate()
        assertEquals("http://proxy.example:8080", Ok.ToUrl())
    }

    @Test
    fun PublicViewHidesPassword() {
        val Config = ProxyConfig(
            Enabled = true,
            Host = "1.2.3.4",
            Port = 8080,
            Password = "secret",
        )
        val View = Config.PublicView()
        assertTrue(View.HasPassword)
        assertEquals("1.2.3.4", View.Host)
    }
}
