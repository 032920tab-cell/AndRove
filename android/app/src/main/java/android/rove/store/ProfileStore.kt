package android.rove.store

import android.content.Context
import com.google.gson.Gson
import com.google.gson.reflect.TypeToken
import android.rove.model.Profile
import android.rove.model.ProxyConfig
import android.rove.security.VaultKeystore
import java.io.File
import javax.crypto.Cipher
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec

/**
 * Profile store: every profile (including `.ROBLOSECURITY` cookies) is written
 * only as AES-GCM ciphertext under the Android Keystore-backed vault key.
 * Plaintext cookies never sit on disk.
 */
class ProfileStore(Context: Context) {
    private val File = File(Context.filesDir, "profiles.vault")
    private val Gson = Gson()
    private val Type = object : TypeToken<MutableList<Profile>>() {}.type

    @Synchronized
    fun ListAll(): List<Profile> {
        if (!File.exists()) return emptyList()
        return try {
            val Plain = Decrypt(File.readBytes())
            Gson.fromJson<MutableList<Profile>>(String(Plain, Charsets.UTF_8), Type) ?: emptyList()
        } catch (_: Exception) {
            emptyList()
        }
    }

    @Synchronized
    fun SaveAll(Profiles: List<Profile>) {
        val Json = Gson.toJson(Profiles).toByteArray(Charsets.UTF_8)
        File.writeBytes(Encrypt(Json))
    }

    @Synchronized
    fun Upsert(Profile: Profile) {
        val List = ListAll().toMutableList()
        val Index = List.indexOfFirst { it.Id == Profile.Id }
        if (Index >= 0) List[Index] = Profile else List.add(Profile)
        SaveAll(List)
    }

    @Synchronized
    fun Remove(Id: String) {
        SaveAll(ListAll().filterNot { it.Id == Id })
    }

    @Synchronized
    fun Get(Id: String): Profile? = ListAll().find { it.Id == Id }

    @Synchronized
    fun SetProxy(Id: String, Proxy: ProxyConfig?) {
        val Profile = Get(Id) ?: return
        Proxy?.Validate()
        Upsert(Profile.copy(Proxy = Proxy))
    }

    private fun VaultKey(): ByteArray = VaultKeystore.LoadOrCreateVaultKey()

    private fun Encrypt(Plain: ByteArray): ByteArray {
        val Key = SecretKeySpec(VaultKey(), "AES")
        val Cipher = Cipher.getInstance("AES/GCM/NoPadding")
        Cipher.init(Cipher.ENCRYPT_MODE, Key)
        val Iv = Cipher.iv
        return Iv + Cipher.doFinal(Plain)
    }

    private fun Decrypt(Blob: ByteArray): ByteArray {
        require(Blob.size > 12) { "Profile vault is damaged" }
        val Key = SecretKeySpec(VaultKey(), "AES")
        val Iv = Blob.copyOfRange(0, 12)
        val Ct = Blob.copyOfRange(12, Blob.size)
        val Cipher = Cipher.getInstance("AES/GCM/NoPadding")
        Cipher.init(Cipher.DECRYPT_MODE, Key, GCMParameterSpec(128, Iv))
        return Cipher.doFinal(Ct)
    }
}
