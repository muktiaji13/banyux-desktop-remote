// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

package org.banyux.desktopremote.store

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import org.banyux.desktopremote.bridge.NativeBridge
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

data class LocalIdentity(
    val deviceId: String,
    val spkiSha256: String,
    val pkcs8Hex: String
) {
    fun pkcs8DerBytes(): ByteArray {
        val clean = pkcs8Hex.trim()
        val out = ByteArray(clean.length / 2)
        for (i in out.indices) {
            out[i] = clean.substring(i * 2, i * 2 + 2).toInt(16).toByte()
        }
        return out
    }
}

data class SavedHostProfile(
    val hostDeviceId: String,
    val hostName: String,
    val spkiSha256: String,
    val pairedAtUnix: Long,
    val lastEndpoint: String,
    val grantedPermissionsBits: Long,
    val endpoints: List<String>
) {
    fun effectiveEndpoints(): List<String> {
        val result = mutableListOf<String>()
        for (ep in endpoints) {
            val t = ep.trim()
            if (t.isNotEmpty() && !result.contains(t)) {
                result.add(t)
            }
        }
        val last = lastEndpoint.trim()
        if (last.isNotEmpty() && !result.contains(last)) {
            result.add(last)
        }
        return result
    }

    fun toKnownHostJson(): JSONObject {
        val epsArr = JSONArray()
        effectiveEndpoints().forEach { epsArr.put(it) }
        return JSONObject().apply {
            put("host_device_id", hostDeviceId)
            put("host_name", hostName)
            put("spki_sha256", spkiSha256.lowercase())
            put("paired_at_unix", pairedAtUnix)
            put("last_endpoint", lastEndpoint)
            put("granted_permissions_bits", grantedPermissionsBits)
            put("endpoints", epsArr)
        }
    }

    companion object {
        fun fromKnownHostJson(obj: JSONObject): SavedHostProfile {
            val eps = mutableListOf<String>()
            val arr = obj.optJSONArray("endpoints")
            if (arr != null) {
                for (i in 0 until arr.length()) {
                    val v = arr.optString(i, "").trim()
                    if (v.isNotEmpty() && !eps.contains(v)) {
                        eps.add(v)
                    }
                }
            }
            val lastEp = obj.optString("last_endpoint", "").trim()
            if (lastEp.isNotEmpty() && !eps.contains(lastEp)) {
                eps.add(lastEp)
            }
            return SavedHostProfile(
                hostDeviceId = obj.getString("host_device_id"),
                hostName = obj.optString("host_name", "BANYUX-Host"),
                spkiSha256 = obj.getString("spki_sha256").lowercase(),
                pairedAtUnix = obj.optLong("paired_at_unix", System.currentTimeMillis() / 1000L),
                lastEndpoint = if (lastEp.isNotEmpty()) lastEp else eps.firstOrNull().orEmpty(),
                grantedPermissionsBits = obj.optLong("granted_permissions_bits", 0x1FL),
                endpoints = eps
            )
        }
    }
}

class AndroidIdentityStore(private val context: Context) {

    private val identityFile = File(context.filesDir, "identity.enc")
    private val hostsFile = File(context.filesDir, "known_hosts.enc")
    private val prefs = context.getSharedPreferences("bdr_prefs", Context.MODE_PRIVATE)

    @Synchronized
    fun loadOrCreateIdentity(): LocalIdentity {
        if (identityFile.exists()) {
            val decrypted = try {
                decryptFile(identityFile)
            } catch (err: Exception) {
                throw IllegalStateException(
                    "Stored device identity exists but could not be unlocked via Android Keystore; unlock the device or restore a .bdrkey backup instead of regenerating a mismatched key.",
                    err
                )
            }
            val obj = JSONObject(decrypted.decodeToString())
            return LocalIdentity(
                deviceId = obj.getString("device_id"),
                spkiSha256 = obj.getString("spki_sha256"),
                pkcs8Hex = obj.getString("pkcs8_hex")
            )
        }
        val generatedJson = NativeBridge.generateIdentityJson()
        encryptFileAtomic(identityFile, generatedJson.encodeToByteArray())
        val obj = JSONObject(generatedJson)
        return LocalIdentity(
            deviceId = obj.getString("device_id"),
            spkiSha256 = obj.getString("spki_sha256"),
            pkcs8Hex = obj.getString("pkcs8_hex")
        )
    }

    @Synchronized
    fun listHosts(): List<SavedHostProfile> {
        if (!hostsFile.exists()) return emptyList()
        val raw = runCatching { decryptFile(hostsFile) }.getOrNull() ?: return emptyList()
        val arr = runCatching { JSONArray(raw.decodeToString()) }.getOrNull() ?: return emptyList()
        val out = mutableListOf<SavedHostProfile>()
        for (i in 0 until arr.length()) {
            val item = arr.optJSONObject(i) ?: continue
            runCatching { SavedHostProfile.fromKnownHostJson(item) }.getOrNull()?.let { out.add(it) }
        }
        return out
    }

    @Synchronized
    fun upsertHost(profile: SavedHostProfile) {
        val current = listHosts().toMutableList()
        val idx = current.indexOfFirst {
            it.hostDeviceId == profile.hostDeviceId ||
                it.spkiSha256.equals(profile.spkiSha256, ignoreCase = true)
        }
        if (idx >= 0) {
            current[idx] = profile
        } else {
            current.add(0, profile)
        }
        saveHostsInternal(current)
    }

    @Synchronized
    fun removeHost(hostDeviceId: String) {
        val filtered = listHosts().filterNot { it.hostDeviceId == hostDeviceId }
        saveHostsInternal(filtered)
    }

    @Synchronized
    fun exportBdrkeyBytes(passphrase: String): ByteArray {
        val id = loadOrCreateIdentity()
        val arr = JSONArray()
        listHosts().forEach { arr.put(it.toKnownHostJson()) }
        return NativeBridge.exportBdrkey(id.pkcs8Hex, arr.toString(), passphrase)
    }

    @Synchronized
    fun importBdrkeyBytes(blob: ByteArray, passphrase: String): Int {
        val importedJson = NativeBridge.importBdrkeyJson(blob, passphrase)
        val root = JSONObject(importedJson)
        val idObj = JSONObject().apply {
            put("device_id", root.getString("device_id"))
            put("spki_sha256", root.getString("spki_sha256"))
            put("pkcs8_hex", root.getString("pkcs8_hex"))
        }
        encryptFileAtomic(identityFile, idObj.toString().encodeToByteArray())

        val hostsArr = root.optJSONArray("known_hosts") ?: JSONArray()
        var importedCount = 0
        for (i in 0 until hostsArr.length()) {
            val hObj = hostsArr.optJSONObject(i) ?: continue
            val profile = SavedHostProfile.fromKnownHostJson(hObj)
            upsertHost(profile)
            importedCount++
        }
        return importedCount
    }

    fun isVpnExitReminderEnabled(): Boolean =
        prefs.getBoolean(PREF_VPN_REMINDER, true)

    fun setVpnExitReminderEnabled(enabled: Boolean) {
        prefs.edit().putBoolean(PREF_VPN_REMINDER, enabled).apply()
    }

    fun deviceNickname(): String =
        prefs.getString(PREF_NICKNAME, null)
            ?: "${android.os.Build.MANUFACTURER} ${android.os.Build.MODEL}".trim().ifEmpty { "Android-BANYUX" }

    fun setDeviceNickname(name: String) {
        prefs.edit().putString(PREF_NICKNAME, name.trim().ifEmpty { "Android-BANYUX" }).apply()
    }

    private fun saveHostsInternal(hosts: List<SavedHostProfile>) {
        val arr = JSONArray()
        hosts.forEach { arr.put(it.toKnownHostJson()) }
        encryptFileAtomic(hostsFile, arr.toString().encodeToByteArray())
    }

    private fun getOrCreateMasterKey(): SecretKey {
        val ks = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
        val existing = ks.getEntry(KEY_ALIAS, null) as? KeyStore.SecretKeyEntry
        if (existing != null) {
            return existing.secretKey
        }
        val keyGen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE)
        val spec = KeyGenParameterSpec.Builder(
            KEY_ALIAS,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .build()
        keyGen.init(spec)
        return keyGen.generateKey()
    }

    private fun encryptFileAtomic(target: File, plaintext: ByteArray) {
        val cipher = Cipher.getInstance(AES_GCM_MODE)
        cipher.init(Cipher.ENCRYPT_MODE, getOrCreateMasterKey())
        val iv = cipher.iv
        require(iv.size == GCM_IV_BYTES) { "Unexpected GCM IV length ${iv.size}" }
        val ciphertext = cipher.doFinal(plaintext)

        val tmp = File(target.parentFile, ".${target.name}.tmp")
        tmp.outputStream().use { out ->
            out.write(iv)
            out.write(ciphertext)
            out.fd.sync()
        }
        if (!tmp.renameTo(target)) {
            tmp.copyTo(target, overwrite = true)
            tmp.delete()
        }
    }

    private fun decryptFile(source: File): ByteArray {
        val raw = source.readBytes()
        require(raw.size > GCM_IV_BYTES + 16) { "Truncated encrypted store" }
        val iv = raw.copyOfRange(0, GCM_IV_BYTES)
        val body = raw.copyOfRange(GCM_IV_BYTES, raw.size)
        val cipher = Cipher.getInstance(AES_GCM_MODE)
        cipher.init(Cipher.DECRYPT_MODE, getOrCreateMasterKey(), GCMParameterSpec(128, iv))
        return cipher.doFinal(body)
    }

    companion object {
        private const val ANDROID_KEYSTORE = "AndroidKeyStore"
        private const val KEY_ALIAS = "bdr_device_identity_v1"
        private const val AES_GCM_MODE = "AES/GCM/NoPadding"
        private const val GCM_IV_BYTES = 12
        private const val PREF_VPN_REMINDER = "vpn_exit_reminder"
        private const val PREF_NICKNAME = "device_nickname"
        const val MAX_BDRKEY_BYTES = 65_536

        fun readBoundedBdrkeyStream(input: java.io.InputStream): ByteArray {
            val out = java.io.ByteArrayOutputStream()
            val chunk = ByteArray(4096)
            var total = 0
            while (true) {
                val n = input.read(chunk)
                if (n <= 0) break
                total += n
                if (total > MAX_BDRKEY_BYTES) {
                    throw IllegalArgumentException(
                        "File melebihi batas ukuran maksimum .bdrkey ($MAX_BDRKEY_BYTES bytes)"
                    )
                }
                out.write(chunk, 0, n)
            }
            return out.toByteArray()
        }
    }
}
