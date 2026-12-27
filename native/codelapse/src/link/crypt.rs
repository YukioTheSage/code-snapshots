//! What keeps the server, and whoever listens on the way, from reading anything.
//!
//! All computers of a link share one secret of 32 random bytes. It is in the code that a
//! person carries from one to the other, and never goes to the server. Everything else
//! comes from it: the key that content is encrypted with, the names that the server knows
//! the content by, and a pair of keys to sign requests with. The public one is the name of
//! the link on the server. So the server can tell who may read and write there, and has
//! nothing that would let anybody else do it.

use crate::engine::Hash;
use crate::engine::objects::{hash_from_hex, sha256};
use crate::util::hex;
use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, Nonce, UnboundKey};
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use ring::{hkdf, hmac};
use serde::{Deserialize, Serialize};

const SALT: usize = 32;
const TAG: usize = 16;
/// How a code begins, with the version of all this.
const PREFIX: &str = "codelapse1-";

pub struct Keys {
    seal: hkdf::Prk,
    names: hmac::Key,
    sign: Ed25519KeyPair,
}

pub fn random() -> [u8; 32] {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).expect("the system gives no random numbers");
    bytes
}

fn derive(secret: &[u8], what: &str) -> [u8; 32] {
    let mut key = [0; 32];
    let main = hkdf::Salt::new(hkdf::HKDF_SHA256, b"codelapse link 1").extract(secret);
    let what = [what.as_bytes()];
    let okm = main.expand(&what, hkdf::HKDF_SHA256);
    okm.and_then(|okm| okm.fill(&mut key))
        .expect("32 bytes are never too many");
    key
}

impl Keys {
    pub fn new(secret: &str) -> Result<Keys> {
        let secret = hash_from_hex(secret).context("The secret of the link is damaged")?;
        let sign = Ed25519KeyPair::from_seed_unchecked(&derive(&secret, "sign"));
        Ok(Keys {
            seal: hkdf::Prk::new_less_safe(hkdf::HKDF_SHA256, &derive(&secret, "seal")),
            names: hmac::Key::new(hmac::HMAC_SHA256, &derive(&secret, "names")),
            sign: sign.map_err(|_| anyhow!("The secret of the link cannot be used"))?,
        })
    }

    /// The name of the link on the server.
    pub fn room(&self) -> String {
        hex(self.sign.public_key().as_ref())
    }

    pub fn sign(&self, message: &[u8]) -> String {
        hex(self.sign.sign(message).as_ref())
    }

    /// What the server calls some content. The hash itself would tell it who has a file
    /// that is known to it.
    pub fn name_of(&self, hash: &Hash) -> String {
        hex(hmac::sign(&self.names, hash).as_ref())
    }

    /// Every message has a key of its own, so that none is ever used twice.
    fn key(&self, salt: &[u8]) -> LessSafeKey {
        let info = [salt];
        let key = self.seal.expand(&info, &CHACHA20_POLY1305);
        LessSafeKey::new(UnboundKey::from(key.expect("the length is right")))
    }

    /// Compresses and encrypts. about has to be the same to open it.
    pub fn seal(&self, about: &str, data: &[u8]) -> Vec<u8> {
        let salt: [u8; SALT] = random();
        let mut packed = pack(data);
        self.key(&salt)
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key([0; 12]),
                Aad::from(about.as_bytes()),
                &mut packed,
            )
            .expect("it is not too long");
        [&salt[..], &packed].concat()
    }

    pub fn open(&self, about: &str, sealed: &[u8], most: usize) -> Result<Vec<u8>> {
        let wrong = || anyhow!("The server sent something that is not from this link");
        if sealed.len() < SALT + TAG {
            return Err(wrong());
        }
        let (salt, sealed) = sealed.split_at(SALT);
        let mut sealed = sealed.to_vec();
        let nonce = Nonce::assume_unique_for_key([0; 12]);
        let packed = self
            .key(salt)
            .open_in_place(nonce, Aad::from(about.as_bytes()), &mut sealed)
            .map_err(|_| wrong())?;
        unpack(packed, most)
    }
}

/// Four bytes with the length, and the data, compressed.
pub fn pack(data: &[u8]) -> Vec<u8> {
    let level = libdeflater::CompressionLvl::new(6).expect("the level is known");
    let mut compressor = libdeflater::Compressor::new(level);
    let mut out = vec![0; 4 + compressor.deflate_compress_bound(data.len())];
    out[..4].copy_from_slice(&(data.len() as u32).to_le_bytes());
    let length = compressor
        .deflate_compress(data, &mut out[4..])
        .expect("there is enough room");
    out.truncate(4 + length);
    out
}

pub fn unpack(packed: &[u8], most: usize) -> Result<Vec<u8>> {
    let (length, packed) = packed.split_first_chunk().context("It is too short")?;
    let length = u32::from_le_bytes(*length) as usize;
    if length > most {
        bail!("It is too large");
    }
    let mut data = vec![0; length];
    let found = libdeflater::Decompressor::new().deflate_decompress(packed, &mut data);
    if found != Ok(length) {
        bail!("It is damaged");
    }
    Ok(data)
}

pub fn is_signed(room: &str, message: &[u8], signature: &str) -> bool {
    let bytes = |text: &str| -> Option<Vec<u8>> {
        let pairs = (0..text.len()).step_by(2);
        pairs
            .map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok())
            .collect()
    };
    let (Some(room), Some(signature)) = (bytes(room), bytes(signature)) else {
        return false;
    };
    let key = UnparsedPublicKey::new(&ED25519, room);
    key.verify(message, &signature).is_ok()
}

/// What whoever runs a server gives to a link, so that not everybody can use it.
pub fn permit(server_key: &str, room: &str) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA256, server_key.as_bytes());
    hex(hmac::sign(&key, room.as_bytes()).as_ref())
}

pub fn is_permitted(server_key: &str, room: &str, permit: &str) -> bool {
    let key = hmac::Key::new(hmac::HMAC_SHA256, server_key.as_bytes());
    let given = hash_from_hex(permit);
    given.is_some_and(|given| hmac::verify(&key, room.as_bytes(), &given).is_ok())
}

/// All that another computer needs to join.
#[derive(Serialize, Deserialize, PartialEq, Debug)]
pub struct Code {
    #[serde(rename = "u")]
    pub server: String,
    #[serde(rename = "p")]
    pub permit: String,
    #[serde(rename = "s")]
    pub secret: String,
}

impl Code {
    pub fn text(&self) -> Result<String> {
        let mut data = serde_json::to_vec(self)?;
        let check = sha256(&data);
        data.extend(&check[..4]);
        Ok(format!("{PREFIX}{}", BASE64_URL_SAFE_NO_PAD.encode(data)))
    }

    pub fn read(text: &str) -> Result<Code> {
        let text: String = text.split_whitespace().collect();
        let wrong = "This is not a whole code. Copy all of what \"codelapse link code\" shows";
        let data = text.strip_prefix(PREFIX).context(wrong)?;
        let data = BASE64_URL_SAFE_NO_PAD.decode(data).ok().context(wrong)?;
        let (data, check) = data.split_last_chunk::<4>().context(wrong)?;
        if sha256(data)[..4] != *check {
            bail!(wrong);
        }
        serde_json::from_slice(data).context(wrong)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(byte: u8) -> Keys {
        Keys::new(&hex(&[byte; 32])).unwrap()
    }

    #[test]
    fn only_the_same_secret_opens_it() {
        let text = b"function a() {}\n".repeat(50);
        let sealed = keys(1).seal("blob x", &text);
        assert!(sealed.len() < text.len());
        assert_eq!(keys(1).open("blob x", &sealed, 1000).unwrap(), text);
        assert!(keys(2).open("blob x", &sealed, 1000).is_err());
        assert!(keys(1).open("blob y", &sealed, 1000).is_err());
        assert!(keys(1).open("blob x", &sealed, 100).is_err());
        for at in [0, 40, sealed.len() - 1] {
            let mut changed = sealed.clone();
            changed[at] ^= 1;
            assert!(keys(1).open("blob x", &changed, 1000).is_err());
        }
        assert!(keys(1).open("blob x", &[], 1000).is_err());
        // The same text never looks the same twice.
        assert_ne!(sealed, keys(1).seal("blob x", &text));
    }

    #[test]
    fn only_members_can_sign() {
        let (one, two) = (keys(1), keys(2));
        let signature = one.sign(b"GET");
        assert!(is_signed(&one.room(), b"GET", &signature));
        assert!(!is_signed(&one.room(), b"PUT", &signature));
        assert!(!is_signed(&two.room(), b"GET", &signature));
        assert!(!is_signed(&one.room(), b"GET", "zz") && !is_signed("é", b"GET", "é"));
    }

    #[test]
    fn a_code_is_read_whole_or_not_at_all() {
        let code = Code {
            server: "http://10.0.0.5:7420".into(),
            permit: "ab".into(),
            secret: hex(&[7; 32]),
        };
        let text = code.text().unwrap();
        assert_eq!(Code::read(&format!(" {text}\n")).unwrap(), code);
        assert!(Code::read(&text[..text.len() - 1]).is_err());
        assert!(Code::read("").is_err());
    }
}
