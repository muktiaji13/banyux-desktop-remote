// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use remote_core::backup::{
    export_bdrkey, import_bdrkey, BDRKEY_MAGIC, DEFAULT_BDRKEY_PBKDF2_ITERS,
    MAX_BDRKEY_PBKDF2_ITERS,
};
use remote_core::config::KnownHostRecord;
use remote_core::error::RemoteError;
use remote_core::identity::DeviceIdentity;

#[test]
fn test_bdrkey_roundtrip_preserves_identity_and_multi_endpoints() {
    let id = DeviceIdentity::generate().unwrap();
    let host = KnownHostRecord {
        host_device_id: "bdr-0123456789abcdef".to_string(),
        host_name: "Arch-Kos".to_string(),
        spki_sha256: "a".repeat(64),
        paired_at_unix: 1_765_000_000,
        last_endpoint: "100.101.2.3:49420".to_string(),
        granted_permissions_bits: 0x1F,
        endpoints: vec![
            "100.101.2.3:49420".to_string(),
            "192.168.1.20:49420".to_string(),
        ],
    };

    let blob = export_bdrkey(&id, &[host], "kos-aman-2026").unwrap();
    assert_eq!(&blob[..8], BDRKEY_MAGIC);
    let iters = u32::from_be_bytes([blob[8], blob[9], blob[10], blob[11]]);
    assert_eq!(iters, DEFAULT_BDRKEY_PBKDF2_ITERS);

    let restored = import_bdrkey(&blob, "kos-aman-2026").unwrap();
    assert_eq!(restored.identity.device_id(), id.device_id());
    assert_eq!(restored.identity.spki_sha256_hex(), id.spki_sha256_hex());
    assert_eq!(restored.known_hosts.len(), 1);
    assert_eq!(
        restored.known_hosts[0].effective_endpoints(),
        vec!["100.101.2.3:49420", "192.168.1.20:49420"]
    );
}

#[test]
fn test_bdrkey_rejects_wrong_passphrase_and_tampered_ciphertext() {
    let id = DeviceIdentity::generate().unwrap();
    let mut blob = export_bdrkey(&id, &[], "correct-horse-88").unwrap();
    assert!(matches!(
        import_bdrkey(&blob, "wrong-passphrase"),
        Err(RemoteError::AuthenticationFailed(_))
    ));
    let last = blob.len() - 1;
    blob[last] ^= 0x55;
    assert!(matches!(
        import_bdrkey(&blob, "correct-horse-88"),
        Err(RemoteError::AuthenticationFailed(_))
    ));
}

#[test]
fn test_bdrkey_kdf_bounds_and_legacy_endpoints() {
    let id = DeviceIdentity::generate().unwrap();
    assert!(export_bdrkey(&id, &[], "short77").is_err());

    let mut blob = export_bdrkey(&id, &[], "valid-passphrase").unwrap();
    blob[8..12].copy_from_slice(&(DEFAULT_BDRKEY_PBKDF2_ITERS - 1).to_be_bytes());
    assert!(import_bdrkey(&blob, "valid-passphrase").is_err());

    blob[8..12].copy_from_slice(&(MAX_BDRKEY_PBKDF2_ITERS + 1).to_be_bytes());
    assert!(import_bdrkey(&blob, "valid-passphrase").is_err());

    let legacy_toml = r#"
        host_device_id = "bdr-legacy"
        host_name = "BANYUX-Laptop"
        spki_sha256 = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
        paired_at_unix = 1700000000
        last_endpoint = "192.168.1.20:49420"
        granted_permissions_bits = 7
    "#;
    let parsed: KnownHostRecord = toml::from_str(legacy_toml).unwrap();
    assert_eq!(parsed.effective_endpoints(), vec!["192.168.1.20:49420"]);
}
