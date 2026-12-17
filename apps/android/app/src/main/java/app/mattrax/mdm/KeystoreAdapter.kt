package app.mattrax.mdm

import android.content.Context
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyInfo
import android.security.keystore.KeyProperties
import android.security.keystore.StrongBoxUnavailableException
import java.security.Key
import java.security.KeyFactory
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.PrivateKey
import java.security.PublicKey
import java.security.Signature
import java.security.spec.ECGenParameterSpec
import java.util.Base64
import java.util.Collections

/**
 * Android Keystore adapter. Only key generation, signing, public-key lookup,
 * backing detection and deletion live here. Private keys never leave Keystore.
 */
object KeystoreAdapter {
    private const val ANDROID_KEYSTORE = "AndroidKeyStore"
    private const val META_PREFS = "keystore_meta"
    private const val KEY_PUBLIC_PREFIX = "public:"
    private const val KEY_BACKING_PREFIX = "backing:"
    private val ALIAS_PATTERN = Regex("[A-Za-z0-9._:-]{1,256}")

    data class GeneratedKey(val publicKeyDerB64: String, val backing: String)

    fun generate(context: Context, alias: String, preferStrongBox: Boolean): GeneratedKey {
        validateAlias(alias)
        deleteAliasInternal(alias)
        var generatedKey: PublicKey? = null
        var requestedStrongBox = false
        var lastError: Throwable? = null
        if (preferStrongBox) {
            try {
                generatedKey = generateKeyPair(alias, strongBox = true)
                requestedStrongBox = true
            } catch (error: Throwable) {
                lastError = error
                deleteAliasInternal(alias)
            }
        }
        if (generatedKey == null) {
            try {
                generatedKey = generateKeyPair(alias, strongBox = false)
            } catch (error: Throwable) {
                deleteAliasInternal(alias)
                throw IllegalStateException("keystore key generation failed", lastError ?: error)
            }
        }
        val publicKey = loadKeyStore().getCertificate(alias)?.publicKey
            ?: generatedKey
            ?: throw IllegalStateException("generated key has no public key")
        val publicB64 = Base64.getEncoder().encodeToString(publicKey.encoded)
        val backing = detectBackingForAlias(alias, requestedStrongBox)
        prefs(context).edit()
            .putString(KEY_PUBLIC_PREFIX + alias, publicB64)
            .putString(KEY_BACKING_PREFIX + alias, backing)
            .apply()
        return GeneratedKey(publicB64, backing)
    }

    fun sign(alias: String, dataB64: String, algorithm: String): String {
        validateAlias(alias)
        if (algorithm !in setOf("SHA256withECDSA", "SHA384withECDSA", "SHA512withECDSA")) {
            throw IllegalArgumentException("unsupported signature algorithm")
        }
        val data = try {
            Base64.getDecoder().decode(dataB64)
        } catch (_: IllegalArgumentException) {
            throw IllegalArgumentException("invalid base64 data")
        }
        val key = loadKeyStore().getKey(alias, null) as? PrivateKey
            ?: throw IllegalStateException("keystore key not found")
        return Signature.getInstance(algorithm).run {
            initSign(key)
            update(data)
            Base64.getEncoder().encodeToString(sign())
        }
    }

    fun publicKey(context: Context, alias: String): String {
        validateAlias(alias)
        val encoded = loadKeyStore().getCertificate(alias)?.publicKey?.encoded
            ?: prefs(context).getString(KEY_PUBLIC_PREFIX + alias, null)?.let { Base64.getDecoder().decode(it) }
            ?: throw IllegalStateException("keystore key not found")
        return Base64.getEncoder().encodeToString(encoded)
    }

    fun backing(context: Context, alias: String): String {
        validateAlias(alias)
        val key = loadKeyStore().getKey(alias, null) ?: throw IllegalStateException("keystore key not found")
        return detectBacking(key, prefs(context).getString(KEY_BACKING_PREFIX + alias, null) == "strongbox")
    }

    fun delete(context: Context, alias: String) {
        validateAlias(alias)
        deleteAliasInternal(alias)
        prefs(context).edit()
            .remove(KEY_PUBLIC_PREFIX + alias)
            .remove(KEY_BACKING_PREFIX + alias)
            .apply()
    }

    /** Returns the backing of the current device key if one exists, else null. */
    fun currentBackingOrNull(): String? {
        return try {
            val keyStore = loadKeyStore()
            val aliases = Collections.list(keyStore.aliases())
            val alias = aliases.firstOrNull { it.startsWith("dev-key") } ?: aliases.firstOrNull() ?: return null
            keyStore.getKey(alias, null)?.let { detectBacking(it, false) }
        } catch (_: Throwable) {
            null
        }
    }

    private fun generateKeyPair(alias: String, strongBox: Boolean): PublicKey {
        val builder = KeyGenParameterSpec.Builder(
            alias,
            KeyProperties.PURPOSE_SIGN or KeyProperties.PURPOSE_VERIFY,
        )
            .setAlgorithmParameterSpec(ECGenParameterSpec("secp256r1"))
            .setDigests(KeyProperties.DIGEST_SHA256, KeyProperties.DIGEST_SHA384, KeyProperties.DIGEST_SHA512)
            .setUserAuthenticationRequired(false)
        try {
            builder.setIsStrongBoxBacked(strongBox)
        } catch (error: StrongBoxUnavailableException) {
            if (strongBox) throw error
        }
        val generator = KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_EC, ANDROID_KEYSTORE)
        generator.initialize(builder.build())
        return generator.generateKeyPair().public
    }

    private fun detectBackingForAlias(alias: String, requestedStrongBox: Boolean): String {
        val key = loadKeyStore().getKey(alias, null) ?: return if (requestedStrongBox) "strongbox" else "software"
        return detectBacking(key, requestedStrongBox)
    }

    @Suppress("DEPRECATION")
    private fun detectBacking(key: Key, requestedStrongBox: Boolean): String {
        val info = try {
            KeyFactory.getInstance(key.algorithm, ANDROID_KEYSTORE).getKeySpec(key, KeyInfo::class.java)
        } catch (_: Throwable) {
            return if (requestedStrongBox) "strongbox" else "software"
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            return when (info.securityLevel) {
                KeyProperties.SECURITY_LEVEL_STRONGBOX -> "strongbox"
                KeyProperties.SECURITY_LEVEL_TRUSTED_ENVIRONMENT -> "tee"
                else -> "software"
            }
        }
        return when {
            requestedStrongBox -> "strongbox"
            info.isInsideSecureHardware -> "tee"
            else -> "software"
        }
    }

    private fun prefs(context: Context) = context.getSharedPreferences(META_PREFS, Context.MODE_PRIVATE)

    private fun loadKeyStore(): KeyStore = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }

    private fun deleteAliasInternal(alias: String) {
        try {
            val keyStore = loadKeyStore()
            if (keyStore.containsAlias(alias)) keyStore.deleteEntry(alias)
        } catch (_: Throwable) {
            // Deleting an absent alias is a no-op for the caller.
        }
    }

    private fun validateAlias(alias: String) {
        if (!ALIAS_PATTERN.matches(alias)) throw IllegalArgumentException("invalid keystore alias")
    }
}
