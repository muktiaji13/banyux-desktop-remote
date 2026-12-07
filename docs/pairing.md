# Pairing & Key Pinning Flow

Every device in BANYUX Desktop Remote generates a long-term **Ed25519** identity keypair wrapped in a self-signed X.509v3 certificate (`DeviceIdentity`). Its `device_id` (`bdr-<16_hex>`) is derived deterministically from the first 64 bits of `SHA-256(SubjectPublicKeyInfo DER)`.

---

## Step-by-Step Cryptographic Handshake (`ALPN = "banyux-remote-pair/1"`)

```text
Host Owner (banyux-remote-host)                Client (banyux-remote / gtk)
-------------------------------                ----------------------------
1. Issues single-use 180s code:
   "K7M9-P4X2" (32^8 Crockford)
2. Displays code locally only.
                                  <-- TLS 1.3 Handshake -->
                                  (ALPN: banyux-remote-pair/1)
                                  Both present Ed25519 X.509 certs
3. Both sides extract 32-byte
   RFC 8446 Exporter secret E:
   export("EXPORTER-banyux-pair-v1")
4. Client computes proof:
   P_c = HMAC-SHA256(normalized_code,
         "bdr-pair-v1:" || E || ":"
         || host_spki_hex || ":" || client_spki_hex)
                                  <-- PairWireRequest { name, os, P_c } --
5. Host checks per-IP rate limit
   (5 attempts / 60s) & constant-time
   verifies P_c, derives 6-char SAS
   from E, prompts host owner, and
   returns mutual server proof P_s
   ("bdr-pair-srv-v1:").
                                  -- PairWireResponse::Accepted { P_s } ->
7. Host persists inbound client SPKI
   in devices.toml; Client verifies P_s
   + SAS and pins outbound host in
   known_hosts.toml.
```

---

## Key Storage Hierarchy

1. **Primary (`libsecret` / Desktop Keyring)**: `IdentityStore::load_or_create_prefer_keyring` stores and retrieves the Ed25519 PKCS#8 PEM via `secret-tool` (`application = org.banyux.DesktopRemote`) when a desktop Secret Service keyring is unlocked.
2. **Hardened Headless Fallback (`0600` `O_NOFOLLOW`)**: On headless Linux hosts without a Secret Service daemon, keys are written atomically with `0700` directory mode and `0600` file mode via `O_NOFOLLOW`, and refused on load if group or world permission bits (`mode & 0o077 != 0`) are set.
