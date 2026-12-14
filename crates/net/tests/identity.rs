#![allow(clippy::unwrap_used, clippy::expect_used)]
//! The per-install identity key across builds, and the premise of the RUSTSEC-2026-0620 ignore.
//!
//! Every build so far stores the identity as its 32 secret bytes (`IdentityKey::secret`). A key
//! saved by an earlier build must load to the same public identity, or a member's kept seat and
//! the host's ban list stop recognising them after an update.

use syncwatch_net::auth::IdentityKey;

fn hex32(s: &str) -> [u8; 32] {
    let v: Vec<u8> = (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect();
    v.try_into().unwrap()
}

/// RFC 8032 section 7.1, test 1: the stored secret bytes map to the same public key.
#[test]
fn a_stored_secret_loads_to_the_same_identity() {
    let secret = hex32("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60");
    let key = IdentityKey::from_secret(secret);
    assert_eq!(
        key.public().0,
        hex32("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
    );
    // What is saved is exactly what is loaded.
    assert_eq!(key.secret(), secret);
    assert_eq!(
        IdentityKey::from_secret(key.secret()).public(),
        key.public()
    );
}

/// The RUSTSEC-2026-0620 ignore (deny.toml, .cargo/audit.toml) holds only on a stable compiler:
/// curve25519-dalek 4.1.3 compiles its AVX-512 backend only under cfg(nightly). Moving to a
/// nightly or beta toolchain, or forcing a dalek backend, must revisit that ignore.
#[test]
fn toolchain_is_stable() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let toolchain = std::fs::read_to_string(root.join("rust-toolchain.toml")).unwrap();
    let channel = toolchain
        .lines()
        .find_map(|l| l.trim().strip_prefix("channel"))
        .expect("rust-toolchain.toml names a channel")
        .trim_start_matches([' ', '='])
        .trim()
        .trim_matches('"');
    assert!(
        channel == "stable" || channel.chars().all(|c| c.is_ascii_digit() || c == '.'),
        "toolchain channel {channel:?} is not stable: revisit RUSTSEC-2026-0620 in deny.toml"
    );
    let config = std::fs::read_to_string(root.join(".cargo/config.toml")).unwrap_or_default();
    assert!(
        !config.contains("curve25519_dalek_backend") && !config.contains("target-cpu=native"),
        ".cargo/config.toml forces a curve25519-dalek backend or native CPU features"
    );
}
