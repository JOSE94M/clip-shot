//! Cifrado del historial: XChaCha20-Poly1305 con un número aleatorio por dato.

use anyhow::{Result, anyhow};
use chacha20poly1305::{
    AeadCore, KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, OsRng},
};

const NONCE: usize = 24;
pub type Key = [u8; 32];

pub fn new_key() -> Key {
    XChaCha20Poly1305::generate_key(&mut OsRng).into()
}

pub struct Cipher {
    aead: XChaCha20Poly1305,
    hash_key: Key,
}

impl Cipher {
    pub fn new(key: &Key) -> Self {
        Self { aead: XChaCha20Poly1305::new(key.into()), hash_key: blake3::derive_key("clip-rs hash v1", key) }
    }

    pub fn seal(&self, data: &[u8]) -> Result<Vec<u8>> {
        let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
        let sealed = self.aead.encrypt(&nonce, data).map_err(|_| anyhow!("no se ha podido cifrar"))?;
        Ok([nonce.as_slice(), &sealed].concat())
    }

    pub fn open(&self, data: &[u8]) -> Result<Vec<u8>> {
        let (nonce, sealed) = data.split_at_checked(NONCE).ok_or_else(|| anyhow!("dato cifrado incompleto"))?;
        self.aead
            .decrypt(XNonce::from_slice(nonce), sealed)
            .map_err(|_| anyhow!("la clave del llavero no corresponde a este historial"))
    }

    pub fn open_text(&self, data: &[u8]) -> Result<String> {
        Ok(String::from_utf8(self.open(data)?)?)
    }

    /// Identidad con clave: un hash normal permitiría adivinar contraseñas cortas.
    pub fn id(&self, content_hash: &str) -> String {
        blake3::keyed_hash(&self.hash_key, content_hash.as_bytes()).to_hex().to_string()
    }
}
