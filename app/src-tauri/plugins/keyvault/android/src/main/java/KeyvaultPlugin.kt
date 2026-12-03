// The remembered key's biometric seal on Android (and a plain biometric check,
// `confirm`, that confirms a signature instead of its typed word): an AES-256-GCM key in the
// Android Keystore that only a strong biometric check unlocks (one use per
// check, no device-credential fallback) and that Android deletes when
// biometrics are enrolled again. The sealed secret (a random password the
// app made; never the private key) is kept in the app's private preferences.
package com.sivilization.anubisauto.keyvault

import android.app.Activity
import android.content.Context
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import android.util.Base64
import androidx.biometric.BiometricManager
import androidx.biometric.BiometricManager.Authenticators.BIOMETRIC_STRONG
import androidx.biometric.BiometricPrompt
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

@InvokeArg
class PromptArgs {
    var title: String = ""
    var subtitle: String = ""
    var cancel: String = ""
}

@InvokeArg
class SealArgs {
    var secret: String = ""
    var title: String = ""
    var subtitle: String = ""
    var cancel: String = ""
}

@TauriPlugin
class KeyvaultPlugin(private val activity: Activity) : Plugin(activity) {
    private companion object {
        const val ALIAS = "anubisauto-signer-remembered-key"
        const val PREFS = "anubisauto-signer-keyvault"
        const val SEALED = "sealed"
        const val IV = "iv"
        const val TAG_BITS = 128
        const val TRANSFORMATION = "AES/GCM/NoPadding"
    }

    private fun prefs() = activity.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    private fun available(): Boolean =
        BiometricManager.from(activity).canAuthenticate(BIOMETRIC_STRONG) == BiometricManager.BIOMETRIC_SUCCESS

    @Command
    fun status(invoke: Invoke) {
        val result = JSObject()
        result.put("available", available())
        result.put("kind", "")
        invoke.resolve(result)
    }

    @Command
    fun seal(invoke: Invoke) {
        val args = invoke.parseArgs(SealArgs::class.java)
        if (!available()) {
            invoke.reject("No strong biometrics are enrolled.", "unavailable")
            return
        }
        val cipher: Cipher
        try {
            deleteKey()
            prefs().edit().clear().commit()
            cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.ENCRYPT_MODE, newKey())
        } catch (error: Exception) {
            invoke.reject("Keystore setup failed: ${error.message}", "failed")
            return
        }
        authenticate(invoke, args.title, args.subtitle, args.cancel, cipher) { ready ->
            val bytes = args.secret.toByteArray(Charsets.UTF_8)
            val sealed = ready.doFinal(bytes)
            bytes.fill(0)
            prefs().edit().putString(SEALED, encode(sealed)).putString(IV, encode(ready.iv)).commit()
            invoke.resolve()
        }
    }

    @Command
    fun unseal(invoke: Invoke) {
        val args = invoke.parseArgs(PromptArgs::class.java)
        val sealed = prefs().getString(SEALED, null)
        val iv = prefs().getString(IV, null)
        val key = try { loadKey() } catch (error: Exception) { null }
        if (sealed == null || iv == null || key == null) {
            clearAll()
            invoke.reject("Nothing is sealed.", "invalidated")
            return
        }
        if (!available()) {
            invoke.reject("No strong biometrics are enrolled.", "unavailable")
            return
        }
        val cipher = Cipher.getInstance(TRANSFORMATION)
        try {
            cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(TAG_BITS, decode(iv)))
        } catch (error: KeyPermanentlyInvalidatedException) {
            // Biometrics were enrolled again: the key is gone for good.
            clearAll()
            invoke.reject("Biometrics changed.", "invalidated")
            return
        } catch (error: Exception) {
            invoke.reject("Keystore error: ${error.message}", "failed")
            return
        }
        authenticate(invoke, args.title, args.subtitle, args.cancel, cipher) { ready ->
            val plain = ready.doFinal(decode(sealed))
            val result = JSObject()
            result.put("secret", String(plain, Charsets.UTF_8))
            plain.fill(0)
            invoke.resolve(result)
        }
    }

    /** A biometric check only, nothing sealed or read: the owner confirms a signature (instead of typing its word). */
    @Command
    fun confirm(invoke: Invoke) {
        val args = invoke.parseArgs(PromptArgs::class.java)
        if (!available()) {
            invoke.reject("No strong biometrics are enrolled.", "unavailable")
            return
        }
        val host = activity as? FragmentActivity
        if (host == null) {
            invoke.reject("No activity to show the prompt in.", "failed")
            return
        }
        host.runOnUiThread {
            val callback = object : BiometricPrompt.AuthenticationCallback() {
                override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                    invoke.resolve()
                }

                override fun onAuthenticationError(code: Int, message: CharSequence) {
                    invoke.reject(message.toString(), errorKind(code))
                }
            }
            BiometricPrompt(host, ContextCompat.getMainExecutor(host), callback).authenticate(promptInfo(args.title, args.subtitle, args.cancel))
        }
    }

    @Command
    fun clear(invoke: Invoke) {
        clearAll()
        invoke.resolve()
    }

    private fun newKey(): SecretKey {
        val builder = KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setUserAuthenticationRequired(true)
            .setInvalidatedByBiometricEnrollment(true)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            // Every use needs its own strong biometric check; no PIN or pattern.
            builder.setUserAuthenticationParameters(0, KeyProperties.AUTH_BIOMETRIC_STRONG)
        } else {
            @Suppress("DEPRECATION")
            builder.setUserAuthenticationValidityDurationSeconds(-1)
        }
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        generator.init(builder.build())
        return generator.generateKey()
    }

    private fun keyStore(): KeyStore = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

    private fun loadKey(): SecretKey? = keyStore().getKey(ALIAS, null) as SecretKey?

    private fun deleteKey() {
        val store = keyStore()
        if (store.containsAlias(ALIAS)) store.deleteEntry(ALIAS)
    }

    private fun clearAll() {
        try {
            deleteKey()
        } catch (error: Exception) {
            // Nothing to delete.
        }
        prefs().edit().clear().commit()
    }

    /** Show the system prompt; `done` runs with the unlocked cipher. */
    private fun authenticate(invoke: Invoke, title: String, subtitle: String, cancel: String, cipher: Cipher, done: (Cipher) -> Unit) {
        val host = activity as? FragmentActivity
        if (host == null) {
            invoke.reject("No activity to show the prompt in.", "failed")
            return
        }
        host.runOnUiThread {
            val callback = object : BiometricPrompt.AuthenticationCallback() {
                override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                    val ready = result.cryptoObject?.cipher
                    if (ready == null) {
                        invoke.reject("The prompt returned no cipher.", "failed")
                        return
                    }
                    try {
                        done(ready)
                    } catch (error: Exception) {
                        invoke.reject("Crypto failed: ${error.message}", "failed")
                    }
                }

                override fun onAuthenticationError(code: Int, message: CharSequence) {
                    invoke.reject(message.toString(), errorKind(code))
                }
                // onAuthenticationFailed (one unrecognized finger or face): the prompt stays open.
            }
            BiometricPrompt(host, ContextCompat.getMainExecutor(host), callback).authenticate(promptInfo(title, subtitle, cancel), BiometricPrompt.CryptoObject(cipher))
        }
    }

    /** Strong biometrics only, no device-credential fallback. */
    private fun promptInfo(title: String, subtitle: String, cancel: String): BiometricPrompt.PromptInfo =
        BiometricPrompt.PromptInfo.Builder()
            .setTitle(title)
            .apply { if (subtitle.isNotEmpty()) setSubtitle(subtitle) }
            .setNegativeButtonText(cancel)
            .setAllowedAuthenticators(BIOMETRIC_STRONG)
            .setConfirmationRequired(false)
            .build()

    private fun errorKind(code: Int): String = when (code) {
        BiometricPrompt.ERROR_USER_CANCELED, BiometricPrompt.ERROR_NEGATIVE_BUTTON, BiometricPrompt.ERROR_CANCELED -> "cancelled"
        BiometricPrompt.ERROR_LOCKOUT, BiometricPrompt.ERROR_LOCKOUT_PERMANENT -> "lockout"
        BiometricPrompt.ERROR_NO_BIOMETRICS, BiometricPrompt.ERROR_HW_NOT_PRESENT, BiometricPrompt.ERROR_HW_UNAVAILABLE -> "unavailable"
        else -> "failed"
    }

    private fun encode(bytes: ByteArray): String = Base64.encodeToString(bytes, Base64.NO_WRAP)

    private fun decode(text: String): ByteArray = Base64.decode(text, Base64.NO_WRAP)
}
