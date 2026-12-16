//! The keys of the link with Reimagined (bridge.rs). Reimagined makes the same values with the browser's
//! WebCrypto (its background/atlas-bridge.js); the tests below hold values it made from the same inputs.
//!
//! - Pairing: each side makes half of a key (ECDH P-256). The pairing key is an HMAC of the shared secret, and the
//!   code the player types in Reimagined is made from both halves. Neither the key nor the secret is ever sent.
//! - Connecting again: each side sends a fresh number and proves with the pairing key that it holds it; the
//!   connection's key is made from the pairing key and both numbers.
//! - After that every message is sealed with AES-256-GCM and numbered each way from 0.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use hmac::{Hmac, Mac};
use p256::elliptic_curve::sec1::ToEncodedPoint;
use p256::{ecdh, PublicKey, SecretKey};
use sha2::{Digest, Sha256};

/// No 0/O or 1/I: the player reads the code here and types it in Reimagined.
const CODE_LETTERS: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Lowercase hex only, as Reimagined writes it.
pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || !s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

/// 32 bytes as 64 lowercase hex letters (a fresh number, a proof, the hash of a half).
pub fn is_hex64(s: &str) -> bool {
    s.len() == 64 && unhex(s).is_some()
}

/// A fresh random number, as 64 hex letters.
pub fn random_hex() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
    Ok(hex(&bytes))
}

pub fn mac(key: &[u8], text: &str) -> [u8; 32] {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC takes a key of any length");
    m.update(text.as_bytes());
    m.finalize().into_bytes().into()
}

pub fn mac_hex(key: &[u8], text: &str) -> String {
    hex(&mac(key, text))
}

/// Equal proofs, compared in time that does not depend on where they differ.
pub fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// A pairing made with Reimagined: the key both sides keep and the code the player types there.
pub struct Made {
    pub key: [u8; 32],
    pub code: String,
}

/// Atlas' half of a new pairing key.
pub struct Half {
    secret: SecretKey,
    public: String,
}

impl Half {
    pub fn new() -> Result<Half, String> {
        loop {
            let mut bytes = [0u8; 32];
            getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
            // Almost every 32 bytes are a valid secret; the rest (zero, or past the curve's order) are drawn again.
            if let Ok(secret) = SecretKey::from_slice(&bytes) {
                return Ok(Half::from(secret));
            }
        }
    }

    fn from(secret: SecretKey) -> Half {
        let public = hex(secret.public_key().to_encoded_point(false).as_bytes());
        Half { secret, public }
    }

    /// The public half, uncompressed (65 bytes) in hex.
    pub fn public(&self) -> &str {
        &self.public
    }

    /// The pairing from Reimagined's half (hex), which must hash to what its hello promised; none for anything else.
    pub fn join(&self, theirs: &str, promise: &str) -> Option<Made> {
        let bytes = unhex(theirs)?;
        if bytes.len() != 65 || !same(&hex(&Sha256::digest(&bytes)), promise) {
            return None;
        }
        let them = PublicKey::from_sec1_bytes(&bytes).ok()?;
        let shared = ecdh::diffie_hellman(self.secret.to_nonzero_scalar(), them.as_affine());
        let both = format!("{theirs}:{}", self.public);
        let sum = Sha256::digest(format!("code:{both}").as_bytes());
        Some(Made {
            key: mac(shared.raw_secret_bytes(), &format!("token:{both}")),
            code: sum[..4].iter().map(|b| CODE_LETTERS[(b & 31) as usize] as char).collect(),
        })
    }
}

/// The messages of one connection after both proofs.
pub struct Sealer {
    aes: Aes256Gcm,
    sent: u32,
    got: u32,
}

impl Sealer {
    pub fn new(key: &[u8; 32]) -> Sealer {
        Sealer { aes: Aes256Gcm::new(key.into()), sent: 0, got: 0 }
    }

    pub fn seal(&mut self, plain: &[u8]) -> Vec<u8> {
        let n = nonce(1, self.sent);
        self.sent += 1;
        // Fails only past 64 GB; an empty message would not open in Reimagined, which then closes.
        self.aes.encrypt(&n, plain).unwrap_or_default()
    }

    /// The next message from Reimagined, or none when it does not open (not Reimagined's, or out of order).
    pub fn open(&mut self, sealed: &[u8]) -> Option<Vec<u8>> {
        let n = nonce(2, self.got);
        self.got += 1;
        self.aes.decrypt(&n, sealed).ok()
    }
}

/// Who sent it (1 Atlas, 2 Reimagined) and its number on the connection.
fn nonce(from: u8, n: u32) -> Nonce<aes_gcm::aead::consts::U12> {
    let mut v = [0u8; 12];
    v[0] = from;
    v[8..].copy_from_slice(&n.to_be_bytes());
    v.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    // The same inputs and values as Reimagined's tests/atlas-bridge.test.js (VECTORS): pairing key 'ab' x 32, the
    // numbers '01' x 32 (Reimagined) and '02' x 32 (Atlas), private halves '11' x 32 (Reimagined) and '22' x 32 (Atlas).
    const KEY: &str = "abababababababababababababababababababababababababababababababab";
    const REIMAGINED_HALF: &str = "040217e617f0b6443928278f96999e69a23a4f2c152bdf6d6cdf66e5b80282d4ed194a7debcb97712d2dda3ca85aa8765a56f45fc758599652f2897c65306e5794";

    #[test]
    fn proofs_and_link_key_match_reimagined() {
        let key = unhex(KEY).unwrap();
        let both = format!("{}:{}", "01".repeat(32), "02".repeat(32));
        assert_eq!(mac_hex(&key, &format!("atlas:{both}")), "64187815c56c384240ce26b7d9ad51480cc6acd7c02ac4c62fb7c6ba470d0697");
        assert_eq!(mac_hex(&key, &format!("reimagined:{both}")), "622e4c21134b0510ac58ccf6bffae4918be1c46c2d6a270a3af72c87eed563c5");
        let link = mac(&key, &format!("key:{both}"));
        assert_eq!(hex(&link), "257afea144e71b13b8b5dc49fbf0ea5336ac6cc5e8b773dbae3b11cf882153fe");
        // Reimagined's second message, {"t":"ping"}, opens here; the first number does not open it, nor does a change.
        let ping = unhex("32ce7dca61ae82a4603c7c4effd3e8f9738556cae7ccc8259ed9407e").unwrap();
        let mut s = Sealer::new(&link);
        assert!(s.open(&ping).is_none(), "message 0 is not message 1");
        assert_eq!(s.open(&ping).as_deref(), Some(&br#"{"t":"ping"}"#[..]));
        let mut bent = ping.clone();
        bent[0] ^= 1;
        assert!(Sealer { got: 1, ..Sealer::new(&link) }.open(&bent).is_none());
        // Atlas' own messages: numbered, and never what Reimagined would send.
        let mut a = Sealer::new(&link);
        let (first, second) = (a.seal(b"x"), a.seal(b"x"));
        assert_ne!(first, second);
        assert!(Sealer::new(&link).open(&first).is_none(), "a message of Atlas' does not open as one of Reimagined's");
    }

    #[test]
    fn pairing_matches_reimagined() {
        let atlas = Half::from(SecretKey::from_slice(&[0x22; 32]).unwrap());
        assert_eq!(atlas.public(), "04d65a93977caa3d1b081852ff57a79e465f1660577304baead505dd3a48589cf350185e895372df6221ea3a137557e473fddb6755f05bd507c3c533fce9c91285");
        let promise = "2bad0fd610d99eae443e932a26142bca1e5fa995b4518452827e78ef1f317ff0";
        let made = atlas.join(REIMAGINED_HALF, promise).unwrap();
        assert_eq!(hex(&made.key), "a3ce53126e8a4dba657d5655ab5fadcaceaf253959d21b738df8c0d6a217734e");
        assert_eq!(made.code, "J643");
        // A half that is not the promised one, not lowercase hex, or not a point on the curve.
        assert!(atlas.join(REIMAGINED_HALF, &"0".repeat(64)).is_none());
        assert!(atlas.join(&REIMAGINED_HALF.to_uppercase(), promise).is_none());
        let off_curve = format!("04{}", "00".repeat(64));
        assert!(atlas.join(&off_curve, &hex(&Sha256::digest(unhex(&off_curve).unwrap()))).is_none());
        // A fresh half of Atlas' makes another key and code with the same half of Reimagined's.
        let fresh = Half::new().unwrap().join(REIMAGINED_HALF, promise).unwrap();
        assert_ne!(fresh.key, made.key);
        assert!(fresh.code.bytes().all(|b| CODE_LETTERS.contains(&b)) && fresh.code.len() == 4);
    }

    #[test]
    fn hex_and_compare() {
        assert_eq!(unhex("00ff10"), Some(vec![0, 255, 16]));
        assert!(unhex("0").is_none() && unhex("0g").is_none() && unhex("AB").is_none());
        assert!(is_hex64(KEY) && !is_hex64(&KEY[1..]) && !is_hex64(&KEY.to_uppercase()));
        assert_eq!(random_hex().unwrap().len(), 64);
        assert!(same("abc", "abc") && !same("abc", "abd") && !same("abc", "ab"));
    }
}
