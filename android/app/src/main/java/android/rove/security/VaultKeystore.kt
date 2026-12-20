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
 * `.ROBLOSECURITY` cookie. Replaces macOS Keychain on mobile — never calls
 * into desktop `keyring` / Keychain APIs.
 *
 * Layout:
 * - Keystore entry alias [Alias] holds an AES-256 key that never leaves TEE/StrongBox.
 * - App-private file `vault_key.enc` stores the 32-byte vault key encrypted under that
 *   Keystore key (IV || ciphertext).
 *
 * Native (Rust) side can also call [nativeLoadKey] / [nativeStoreKey] via JNI
 * symbols `RoveAndroidLoadVaultKey` / `RoveAndroidStoreVaultKey`.
 */
object VaultKeystore {
    const val Alias = "wtf.rove.android.vault-key"
    private const val AndroidKeyStore = "AndroidKeyStore"
    private const val EncFileName = "vault_key.enc"
    private const val GcmTagBits = 128

    @Volatile
    private var AppContext: Context? = null

    fun Init(Context: Context) {
        AppContext = Context.applicationContext
        EnsureKeystoreKey()
    }

    /** Load or create the 32-byte vault key used to AES-GCM encrypt the cookie vault. */
    fun LoadOrCreateVaultKey(): ByteArray {
        val Context = AppContext
            ?: throw IllegalStateException("VaultKeystore.Init was not called")
        val File = File(Context.filesDir, EncFileName)
        if (File.exists()) {
            return Decrypt(File.readBytes())
        }
        val Key = ByteArray(32).also { java.security.SecureRandom().nextBytes(it) }
        File.writeBytes(Encrypt(Key))
        return Key
    }

    fun StoreVaultKey(Key: ByteArray) {
        require(Key.size == 32) { "Vault key must be 32 bytes" }
        val Context = AppContext
            ?: throw IllegalStateException("VaultKeystore.Init was not called")
        File(Context.filesDir, EncFileName).writeBytes(Encrypt(Key))
    }

    // --- JNI entry points (called from Rust when the native lib is linked) ---

    @JvmStatic
    fun nativeLoadKey(Out: ByteArray): Int {
        return try {
            val Key = LoadOrCreateVaultKey()
            if (Out.size < 32) return 0
            System.arraycopy(Key, 0, Out, 0, 32)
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
        val KeyGenerator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, AndroidKeyStore)
        val Spec = KeyGenParameterSpec.Builder(
            Alias,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setUserAuthenticationRequired(false)
            .build()
        KeyGenerator.init(Spec)
        KeyGenerator.generateKey()
    }

    private fun Secret(): SecretKey {
        val Ks = KeyStore.getInstance(AndroidKeyStore).apply { load(null) }
        val Entry = Ks.getEntry(Alias, null) as KeyStore.SecretKeyEntry
        return Entry.secretKey
    }

    private fun Encrypt(Plain: ByteArray): ByteArray {
        val Cipher = Cipher.getInstance("AES/GCM/NoPadding")
        Cipher.init(Cipher.ENCRYPT_MODE, Secret())
        val Iv = Cipher.iv
        val Ct = Cipher.doFinal(Plain)
        return Iv + Ct
    }

    private fun Decrypt(Blob: ByteArray): ByteArray {
        require(Blob.size > 12) { "Encrypted vault key is damaged" }
        val Iv = Blob.copyOfRange(0, 12)
        val Ct = Blob.copyOfRange(12, Blob.size)
        val Cipher = Cipher.getInstance("AES/GCM/NoPadding")
        Cipher.init(Cipher.DECRYPT_MODE, Secret(), GCMParameterSpec(GcmTagBits, Iv))
        return Cipher.doFinal(Ct)
    }

    /** Encode for diagnostics only — never log the raw key. */
    fun Fingerprint(): String {
        val Key = LoadOrCreateVaultKey()
        val Digest = java.security.MessageDigest.getInstance("SHA-256").digest(Key)
        return Base64.encodeToString(Digest, Base64.NO_WRAP).take(16)
    }
}
