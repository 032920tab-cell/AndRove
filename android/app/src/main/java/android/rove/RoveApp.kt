package android.rove

import android.app.Application
import android.rove.security.VaultKeystore
import android.rove.store.ProfileStore

class RoveApp : Application() {
    lateinit var Profiles: ProfileStore
        private set

    override fun onCreate() {
        super.onCreate()
        // Android Keystore holds the key that protects every .ROBLOSECURITY
        // cookie. Never use macOS Keychain on this platform.
        VaultKeystore.Init(this)
        Profiles = ProfileStore(this)
    }
}
