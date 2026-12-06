//! Watch-only BIP-32 `xpub`/`tpub` HD address derivation (`0/{index}`) with
//! EIP-55 mixed-case checksums. Never accepts private extended keys (`xprv`/`tprv`).

use hmac::{KeyInit, Mac, SimpleHmac};
use k256::elliptic_curve::Group as _;
use k256::elliptic_curve::sec1::ToEncodedPoint;
use k256::{NonZeroScalar, ProjectivePoint, PublicKey};
use oxsum_core::EvmAddressDeriver;
use sha2::{Digest, Sha256, Sha512};
use tiny_keccak::{Hasher, Keccak};

const XPUB_VERSION: [u8; 4] = [0x04, 0x88, 0xb2, 0x1e];
const TPUB_VERSION: [u8; 4] = [0x04, 0x35, 0x87, 0xcf];
const XPRV_VERSION: [u8; 4] = [0x04, 0x88, 0xad, 0xe4];
const TPRV_VERSION: [u8; 4] = [0x04, 0x35, 0x83, 0x94];

/// Watch-only BIP-32 extended public key deriver for EVM deposit addresses.
#[derive(Clone)]
pub struct EvmXpub {
    public_key: PublicKey,
    chain_code: [u8; 32],
    is_testnet: bool,
}

impl std::fmt::Debug for EvmXpub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EvmXpub")
            .field("is_testnet", &self.is_testnet)
            .finish_non_exhaustive()
    }
}

impl EvmXpub {
    /// Parses a Base58Check-encoded `xpub` or `tpub`. Refuses `xprv`/`tprv` explicitly.
    pub fn parse(encoded: &str) -> Result<Self, String> {
        let decoded = bs58::decode(encoded.trim())
            .into_vec()
            .map_err(|e| format!("invalid BIP-32 extended key encoding: {e}"))?;
        if decoded.len() != 82 {
            return Err(format!(
                "BIP-32 extended key must be 82 Base58Check bytes, got {}",
                decoded.len()
            ));
        }
        let (raw, checksum) = decoded.split_at(78);
        let first = Sha256::digest(raw);
        let second = Sha256::digest(first);
        if &second[..4] != checksum {
            return Err("invalid BIP-32 extended key Base58Check checksum".to_owned());
        }
        let version: [u8; 4] = [raw[0], raw[1], raw[2], raw[3]];
        if version == XPRV_VERSION || version == TPRV_VERSION {
            return Err(
                "private extended keys (xprv/tprv) are forbidden on the server; \
                 configure a watch-only xpub/tpub"
                    .to_owned(),
            );
        }
        let is_testnet = if version == XPUB_VERSION {
            false
        } else if version == TPUB_VERSION {
            true
        } else {
            return Err("extended key must use xpub or tpub version prefix".to_owned());
        };
        let mut chain_code = [0u8; 32];
        chain_code.copy_from_slice(&raw[13..45]);
        let public_key = PublicKey::from_sec1_bytes(&raw[45..78])
            .map_err(|e| format!("invalid compressed secp256k1 pubkey in xpub: {e}"))?;
        Ok(Self {
            public_key,
            chain_code,
            is_testnet,
        })
    }

    /// Returns true if parsed from a `tpub` testnet extended key.
    #[must_use]
    pub fn is_testnet(&self) -> bool {
        self.is_testnet
    }

    /// Derives the non-hardened child EIP-55 address at relative path `0/{index}`.
    pub fn derive_address_at(&self, index: u32) -> Result<String, String> {
        if index >= 0x8000_0000 {
            return Err("hardened child index is impossible from xpub".to_owned());
        }
        let (branch_key, branch_cc) = ckd_pub(&self.public_key, &self.chain_code, 0)?;
        let (leaf_key, _) = ckd_pub(&branch_key, &branch_cc, index)?;
        Ok(pubkey_to_eip55(&leaf_key))
    }
}

impl EvmAddressDeriver for EvmXpub {
    fn derive_address(&self, index: u32) -> Result<String, String> {
        self.derive_address_at(index)
    }
}

fn ckd_pub(
    parent: &PublicKey,
    chain_code: &[u8; 32],
    index: u32,
) -> Result<(PublicKey, [u8; 32]), String> {
    if index >= 0x8000_0000 {
        return Err("cannot derive hardened index from public key".to_owned());
    }
    let compressed = parent.to_encoded_point(true);
    let mut mac = <SimpleHmac<Sha512> as KeyInit>::new_from_slice(chain_code)
        .map_err(|_| "HMAC-SHA512 init failed".to_owned())?;
    mac.update(compressed.as_bytes());
    mac.update(&index.to_be_bytes());
    let out = mac.finalize().into_bytes();

    let tweak_bytes: [u8; 32] = out[0..32]
        .try_into()
        .map_err(|_| "BIP-32 HMAC left half length error".to_owned())?;
    let tweak: NonZeroScalar = Option::from(NonZeroScalar::from_repr(tweak_bytes.into()))
        .ok_or_else(|| "invalid BIP-32 derived child scalar".to_owned())?;
    let child_point =
        ProjectivePoint::GENERATOR * *tweak + ProjectivePoint::from(parent.as_affine());
    if bool::from(child_point.is_identity()) {
        return Err("derived point at infinity".to_owned());
    }
    let child_key = PublicKey::from_affine(child_point.to_affine())
        .map_err(|_| "invalid child affine point".to_owned())?;
    let mut next_cc = [0u8; 32];
    next_cc.copy_from_slice(&out[32..64]);
    Ok((child_key, next_cc))
}

/// Computes the EIP-55 checksummed EVM address for a secp256k1 [`PublicKey`].
#[must_use]
pub fn pubkey_to_eip55(pubkey: &PublicKey) -> String {
    let uncompressed = pubkey.to_encoded_point(false);
    let mut hasher = Keccak::v256();
    hasher.update(&uncompressed.as_bytes()[1..65]);
    let mut digest = [0u8; 32];
    hasher.finalize(&mut digest);
    checksum_address(&digest[12..32])
}

/// Formats 20 address bytes as an EIP-55 mixed-case checksum address (`0x...`).
#[must_use]
pub fn checksum_address(addr_bytes: &[u8]) -> String {
    let mut lower = String::with_capacity(40);
    for b in addr_bytes {
        lower.push_str(&format!("{b:02x}"));
    }
    let mut hasher = Keccak::v256();
    hasher.update(lower.as_bytes());
    let mut hash = [0u8; 32];
    hasher.finalize(&mut hash);

    let mut out = String::with_capacity(42);
    out.push_str("0x");
    for (idx, ch) in lower.chars().enumerate() {
        let nibble = if idx % 2 == 0 {
            hash[idx / 2] >> 4
        } else {
            hash[idx / 2] & 0x0f
        };
        if ch.is_ascii_alphabetic() && nibble >= 8 {
            out.push(ch.to_ascii_uppercase());
        } else {
            out.push(ch);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xprv_and_tprv_are_explicitly_refused() {
        let xprv = "xprv9s21ZrQH143K3QTDL4LXw2F7HEK3wJUD2nW2nRk4stbPy6cq3jPPqjiChkVvvNKmPGJxWUtg6LnF5kejMRNNU3TGtRBeJgk33yuGBxrMPHi";
        let err = EvmXpub::parse(xprv).unwrap_err();
        assert!(err.contains("xprv"), "{err}");

        let tprv = "tprv8ZgxMBicQKsPd7Uf69XL1XwhmjHopUGep8GuEiJDZmbQz6o58LninorQAfcKTWw519Q37i97p13mX4G4uV739w29G3vD8D77p79M8c1Q9fE";
        assert!(EvmXpub::parse(tprv).is_err());
    }

    #[test]
    fn derives_deterministic_eip55_addresses_from_bip32_xpub() {
        // BIP-32 test vector 1 chain m account xpub -> derive m/0/0 and m/0/1
        let xpub = "xpub661MyMwAqRbcFtXgS5sYJABqqG9YLmC4Q1Rdap9gSE8NqtwybGhePY2gZ29ESFjqJoCu1Rupje8YtGqsefD265TMg7usUDFdp6W1EGMcet8";
        let deriver = EvmXpub::parse(xpub).unwrap();
        let addr0 = deriver.derive_address_at(0).unwrap();
        let addr1 = deriver.derive_address_at(1).unwrap();
        assert!(addr0.starts_with("0x") && addr0.len() == 42, "{addr0}");
        assert!(addr1.starts_with("0x") && addr1.len() == 42, "{addr1}");
        assert_ne!(addr0, addr1);
        assert_eq!(addr0, deriver.derive_address_at(0).unwrap());

        // Verify EIP-55 round-trip matches checksum_address on decoded bytes.
        let mut decoded = [0u8; 20];
        for i in 0..20 {
            decoded[i] = u8::from_str_radix(&addr0[2 + i * 2..4 + i * 2], 16).unwrap();
        }
        assert_eq!(addr0, checksum_address(&decoded));
    }

    #[test]
    fn eip55_matches_official_test_vector() {
        let mut raw = [0u8; 20];
        let hex = "5aaeb6053f3e94c9b9a09f33669435e7ef1beaed";
        for i in 0..20 {
            raw[i] = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap();
        }
        assert_eq!(
            checksum_address(&raw),
            "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed"
        );
    }
}
