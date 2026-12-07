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
   P = HMAC-SHA256(normalized_code,
       "BDR-PAIR-PROOF-v1" || E
       || host_spki_hex || client_spki_hex)
                                  <-- PairWireRequest { name, os, P } --
5. Host checks per-IP rate limit
   (5 attempts / 60s) & constant-time
   verifies P against active ticket.
6. Both sides derive 6-char SAS
   from E (e.g. "9F4A2C") and prompt
   host owner to approve & select
   PermissionsMask.
                                  -- PairWireResponse::Accepted ------->
7. Host persists client SPKI + grants
   atomically in devices.toml &
   permissions.toml; Client pins
   host SPKI SHA-256 permanently.
```

---

## Key Storage Hierarchy

1. **Primary (`libsecret` / Desktop Keyring)**: `IdentityStore::load_or_create_prefer_keyring` stores and retrieves the Ed25519 PKCS#8 PEM via `secret-tool` (`application = org.banyux.DesktopRemote`) when a desktop Secret Service keyring is unlocked.
2. **Hardened Headless Fallback (`0600` `O_NOFOLLOW`)**: On headless Linux hosts without a Secret Service daemon, keys are written atomically with `0700` directory mode and `0600` file mode via `O_NOFOLLOW`, and refused on load if group or world permission bits (`mode & 0o077 != 0`) are set.
