package android.rove.security

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import java.io.File
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Android Keystore wrapper for the Rove vault AES key that protects every
 * `.ROBLOSECURITY` cookie. Replaces macOS Keychain on mobile.
 */
object VaultKeystore {
    const val Alias = "wtf.rove.android.vault-key"
    private const val AndroidKeyStore = "AndroidKeyStore"
    private const val EncFileName = "vault_key.enc"
    private const val GcmTagBits = 128

    @Volatile
    private var AppContext: Context? = null

    fun Init(AppCtx: Context) {
        AppContext = AppCtx.applicationContext
        EnsureKeystoreKey()
    }

    fun LoadOrCreateVaultKey(): ByteArray {
        val Ctx = AppContext
            ?: throw IllegalStateException("VaultKeystore.Init was not called")
        val EncFile = File(Ctx.filesDir, EncFileName)
        if (EncFile.exists()) {
            return Decrypt(EncFile.readBytes())
        }
        val KeyBytes = ByteArray(32).also { java.security.SecureRandom().nextBytes(it) }
        EncFile.writeBytes(Encrypt(KeyBytes))
        return KeyBytes
    }

    fun StoreVaultKey(KeyBytes: ByteArray) {
        require(KeyBytes.size == 32) { "Vault key must be 32 bytes" }
        val Ctx = AppContext
            ?: throw IllegalStateException("VaultKeystore.Init was not called")
        File(Ctx.filesDir, EncFileName).writeBytes(Encrypt(KeyBytes))
    }

    @JvmStatic
    fun nativeLoadKey(Out: ByteArray): Int {
        return try {
            val KeyBytes = LoadOrCreateVaultKey()
            if (Out.size < 32) return 0
            System.arraycopy(KeyBytes, 0, Out, 0, 32)
            1
        } catch (_: Exception) {
            0
        }
    }

    @JvmStatic
    fun nativeStoreKey(Data: ByteArray): Int {
        return try {
            if (Data.size != 32) return 0
            StoreVaultKey(Data)
            1
        } catch (_: Exception) {
            0
        }
    }

    private fun EnsureKeystoreKey() {
        val Ks = KeyStore.getInstance(AndroidKeyStore).apply { load(null) }
        if (Ks.containsAlias(Alias)) return
        val Generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, AndroidKeyStore)
        val Spec = KeyGenParameterSpec.Builder(
            Alias,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setUserAuthenticationRequired(false)
            .build()
        Generator.init(Spec)
        Generator.generateKey()
    }

    private fun Secret(): SecretKey {
        val Ks = KeyStore.getInstance(AndroidKeyStore).apply { load(null) }
        val Entry = Ks.getEntry(Alias, null) as KeyStore.SecretKeyEntry
        return Entry.secretKey
    }

    private fun Encrypt(Plain: ByteArray): ByteArray {
        val CipherInst = Cipher.getInstance("AES/GCM/NoPadding")
        CipherInst.init(Cipher.ENCRYPT_MODE, Secret())
        val Iv = CipherInst.iv
        val Ct = CipherInst.doFinal(Plain)
        return Iv + Ct
    }

    private fun Decrypt(Blob: ByteArray): ByteArray {
        require(Blob.size > 12) { "Encrypted vault key is damaged" }
        val Iv = Blob.copyOfRange(0, 12)
        val Ct = Blob.copyOfRange(12, Blob.size)
        val CipherInst = Cipher.getInstance("AES/GCM/NoPadding")
        CipherInst.init(Cipher.DECRYPT_MODE, Secret(), GCMParameterSpec(GcmTagBits, Iv))
        return CipherInst.doFinal(Ct)
    }

    fun Fingerprint(): String {
        val KeyBytes = LoadOrCreateVaultKey()
        val Digest = java.security.MessageDigest.getInstance("SHA-256").digest(KeyBytes)
        return Base64.encodeToString(Digest, Base64.NO_WRAP).take(16)
    }
}
