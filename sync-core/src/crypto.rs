//! Hashes, random ids, AES-256-GCM boxes and the key agreement between two computers.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use ring::rand::{SecureRandom, SystemRandom};
use ring::{aead, digest, hkdf};
use x25519_dalek::{PublicKey, StaticSecret};

use crate::{Result, PROTOCOL};

pub type Key = [u8; 32];

pub fn random<const N: usize>() -> [u8; N] {
    let mut out = [0; N];
    SystemRandom::new().fill(&mut out).expect("the system's random numbers");
    out
}

/// A random id: 22 characters (items, changes, pictures, computers, accounts).
pub fn new_id() -> String {
    b64(&random::<16>())
}

pub fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn unb64(text: &str) -> Result<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(text).map_err(|e| format!("not base64: {e}"))
}

pub fn unb64_32(text: &str) -> Result<Key> {
    unb64(text)?.try_into().map_err(|_| "not 32 bytes".to_string())
}

/// SHA-256 of the parts, each with its length before it, so no two lists of parts look the same.
pub fn hash(parts: &[&[u8]]) -> Key {
    let mut ctx = digest::Context::new(&digest::SHA256);
    for p in parts.iter().chain(&[PROTOCOL.as_bytes()]) {
        ctx.update(&(p.len() as u64).to_be_bytes());
        ctx.update(p);
    }
    ctx.finish().as_ref().try_into().expect("32 bytes")
}

struct Len32;
impl hkdf::KeyType for Len32 {
    fn len(&self) -> usize {
        32
    }
}

/// A key for one use, from a key and everything it is tied to.
pub fn derive(secret: &Key, salt: &[u8], parts: &[&[u8]]) -> Key {
    let info = hash(parts);
    let mut out = [0; 32];
    hkdf::Salt::new(hkdf::HKDF_SHA256, salt)
        .extract(secret)
        .expand(&[&info], Len32)
        .and_then(|okm| okm.fill(&mut out))
        .expect("HKDF of 32 bytes");
    out
}

fn cipher(key: &Key) -> aead::LessSafeKey {
    aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, key).expect("a 32-byte key"))
}

/// Locks `plain`; `tied` must be the same to open it. The random nonce comes first.
pub fn lock(key: &Key, tied: &[&[u8]], plain: &[u8]) -> Vec<u8> {
    let nonce = random::<12>();
    let mut out = plain.to_vec();
    cipher(key)
        .seal_in_place_append_tag(aead::Nonce::assume_unique_for_key(nonce), aead::Aad::from(hash(tied)), &mut out)
        .expect("a text that fits");
    [nonce.as_slice(), &out].concat()
}

pub fn open(key: &Key, tied: &[&[u8]], locked: &[u8]) -> Result<Vec<u8>> {
    let (nonce, body) = locked.split_at_checked(12).ok_or("too short to open")?;
    let mut body = body.to_vec();
    let nonce = aead::Nonce::assume_unique_for_key(nonce.try_into().expect("12 bytes"));
    let plain = cipher(key)
        .open_in_place(nonce, aead::Aad::from(hash(tied)), &mut body)
        .map_err(|_| "could not be opened with this key".to_string())?;
    Ok(plain.to_vec())
}

/// This computer's own pair.
#[derive(Clone)]
pub struct Pair {
    secret: StaticSecret,
    pub public: Key,
}

impl Pair {
    pub fn new() -> Self {
        Self::from_secret(random())
    }

    pub fn from_secret(secret: Key) -> Self {
        let secret = StaticSecret::from(secret);
        let public = PublicKey::from(&secret).to_bytes();
        Pair { secret, public }
    }

    pub fn secret(&self) -> Key {
        self.secret.to_bytes()
    }

    /// The secret only these two computers can work out. Refuses this computer's own key and keys
    /// that give everybody the same secret.
    pub fn agree(&self, other: &Key) -> Result<Key> {
        if *other == self.public {
            return Err("the other computer sent our own key".into());
        }
        let shared = self.secret.diffie_hellman(&PublicKey::from(*other));
        if !shared.was_contributory() {
            return Err("the other computer sent a useless key".into());
        }
        Ok(shared.to_bytes())
    }
}

impl Default for Pair {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_only_with_the_same_key_and_ties() {
        let key = random();
        let locked = lock(&key, &[b"a", b"bc"], "你好".as_bytes());
        assert_eq!(open(&key, &[b"a", b"bc"], &locked).unwrap(), "你好".as_bytes());
        assert!(open(&key, &[b"ab", b"c"], &locked).is_err());
        assert!(open(&random(), &[b"a", b"bc"], &locked).is_err());
        for at in [0, 12, locked.len() - 1] {
            let mut bent = locked.clone();
            bent[at] ^= 1;
            assert!(open(&key, &[b"a", b"bc"], &bent).is_err());
        }
        assert!(open(&key, &[], &[1, 2]).is_err());
        assert_ne!(lock(&key, &[], b"x"), lock(&key, &[], b"x"));
    }

    #[test]
    fn two_computers_agree_and_bad_keys_are_refused() {
        let (a, b) = (Pair::new(), Pair::new());
        assert_eq!(a.agree(&b.public).unwrap(), b.agree(&a.public).unwrap());
        assert_eq!(Pair::from_secret(a.secret()).public, a.public);
        assert!(a.agree(&a.public).is_err());
        assert!(a.agree(&[0; 32]).is_err());
        let mut one = [0; 32];
        one[0] = 1;
        assert!(a.agree(&one).is_err());
    }

    #[test]
    fn derived_keys_differ_by_every_part() {
        let k = random();
        let all = [derive(&k, b"", &[b"items"]), derive(&k, b"", &[b"roster"]), derive(&k, b"s", &[b"items"]), derive(&k, b"", &[b"item", b"s"])];
        for (i, a) in all.iter().enumerate() {
            assert!(all[i + 1..].iter().all(|b| a != b));
        }
    }
}
