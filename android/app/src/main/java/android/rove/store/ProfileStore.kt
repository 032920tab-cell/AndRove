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
 * Profile store: profiles and `.ROBLOSECURITY` cookies are AES-GCM encrypted
 * under the Android Keystore-backed vault key.
 */
class ProfileStore(AppCtx: Context) {
    private val VaultFile = File(AppCtx.filesDir, "profiles.vault")
    private val GsonInst = Gson()
    private val ListType = object : TypeToken<MutableList<Profile>>() {}.type

    @Synchronized
    fun ListAll(): List<Profile> {
        if (!VaultFile.exists()) return emptyList()
        return try {
            val Plain = Decrypt(VaultFile.readBytes())
            GsonInst.fromJson<MutableList<Profile>>(String(Plain, Charsets.UTF_8), ListType) ?: emptyList()
        } catch (_: Exception) {
            emptyList()
        }
    }

    @Synchronized
    fun SaveAll(Profiles: List<Profile>) {
        val Json = GsonInst.toJson(Profiles).toByteArray(Charsets.UTF_8)
        VaultFile.writeBytes(Encrypt(Json))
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
    fun SetProxy(Id: String, Config: ProxyConfig?) {
        val Profile = Get(Id) ?: return
        Config?.Validate()
        Upsert(Profile.copy(Proxy = Config))
    }

    private fun VaultKey(): ByteArray = VaultKeystore.LoadOrCreateVaultKey()

    private fun Encrypt(Plain: ByteArray): ByteArray {
        val Key = SecretKeySpec(VaultKey(), "AES")
        val CipherInst = Cipher.getInstance("AES/GCM/NoPadding")
        CipherInst.init(Cipher.ENCRYPT_MODE, Key)
        val Iv = CipherInst.iv
        return Iv + CipherInst.doFinal(Plain)
    }

    private fun Decrypt(Blob: ByteArray): ByteArray {
        require(Blob.size > 12) { "Profile vault is damaged" }
        val Key = SecretKeySpec(VaultKey(), "AES")
        val Iv = Blob.copyOfRange(0, 12)
        val Ct = Blob.copyOfRange(12, Blob.size)
        val CipherInst = Cipher.getInstance("AES/GCM/NoPadding")
        CipherInst.init(Cipher.DECRYPT_MODE, Key, GCMParameterSpec(128, Iv))
        return CipherInst.doFinal(Ct)
    }
}
