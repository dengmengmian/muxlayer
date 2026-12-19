use chacha20poly1305::aead::rand_core::RngCore;
use chacha20poly1305::aead::{Aead, KeyInit, OsRng};
use chacha20poly1305::{ChaCha20Poly1305, Nonce};
use hmac::{Hmac, Mac};
use sha2::Sha256;

use crate::errors::AppError;

type HmacSha256 = Hmac<Sha256>;

const NONCE_LEN: usize = 12;

pub struct ClipboardCipher {
    key: [u8; 32],
}

impl ClipboardCipher {
    pub fn from_key_bytes(key: [u8; 32]) -> Self {
        Self { key }
    }

    pub fn encrypt(&self, aad: &[u8], plain: &[u8]) -> Result<Vec<u8>, AppError> {
        let cipher = ChaCha20Poly1305::new_from_slice(&self.key)
            .map_err(|e| AppError::internal(format!("cipher init: {e}")))?;
        let mut nonce_bytes = [0u8; NONCE_LEN];
        OsRng.fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);
        let mut out = cipher
            .encrypt(nonce, chacha20poly1305::aead::Payload { msg: plain, aad })
            .map_err(|e| AppError::internal(format!("encrypt: {e}")))?;
        let mut packed = nonce_bytes.to_vec();
        packed.append(&mut out);
        Ok(packed)
    }

    pub fn decrypt(&self, aad: &[u8], packed: &[u8]) -> Result<Vec<u8>, AppError> {
        if packed.len() < NONCE_LEN + 16 {
            return Err(AppError::new("clipboard_crypto", "ciphertext too short"));
        }
        let (nonce_bytes, cipher) = packed.split_at(NONCE_LEN);
        let cipher_box = ChaCha20Poly1305::new_from_slice(&self.key)
            .map_err(|e| AppError::internal(format!("cipher init: {e}")))?;
        let nonce = Nonce::from_slice(nonce_bytes);
        cipher_box
            .decrypt(nonce, chacha20poly1305::aead::Payload { msg: cipher, aad })
            .map_err(|e| AppError::new("clipboard_crypto", format!("decrypt failed: {e}")))
    }

    pub fn fingerprint(&self, entry_id: &str, content: &[u8]) -> String {
        let mut mac =
            <HmacSha256 as Mac>::new_from_slice(&self.key).expect("HMAC accepts 32-byte keys");
        mac.update(entry_id.as_bytes());
        mac.update(content);
        hex::encode(mac.finalize().into_bytes())
    }
}

pub fn load_or_create_master_key(service: &str, account: &str) -> Result<[u8; 32], AppError> {
    let entry = keyring::Entry::new(service, account)
        .map_err(|e| AppError::new("clipboard_key", format!("keyring open: {e}")))?;
    match entry.get_password() {
        Ok(hex_key) => decode_key_hex(&hex_key),
        Err(keyring::Error::NoEntry) => {
            let key = random_key();
            let encoded = hex::encode(key);
            entry
                .set_password(&encoded)
                .map_err(|e| AppError::new("clipboard_key", format!("keyring write: {e}")))?;
            Ok(key)
        }
        Err(e) => Err(AppError::new("clipboard_key", format!("keyring read: {e}"))),
    }
}

fn random_key() -> [u8; 32] {
    let mut key = [0u8; 32];
    OsRng.fill_bytes(&mut key);
    key
}

fn decode_key_hex(hex_key: &str) -> Result<[u8; 32], AppError> {
    let bytes = hex::decode(hex_key.trim())
        .map_err(|e| AppError::new("clipboard_key", format!("bad key hex: {e}")))?;
    if bytes.len() != 32 {
        return Err(AppError::new(
            "clipboard_key",
            "master key must be 32 bytes",
        ));
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&bytes);
    Ok(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_encrypt_decrypt() {
        let cipher = ClipboardCipher::from_key_bytes([7u8; 32]);
        let plain = b"hello clipboard";
        let aad = b"entries:test-id:1:payload";
        let packed = cipher.encrypt(aad, plain).expect("encrypt");
        let back = cipher.decrypt(aad, &packed).expect("decrypt");
        assert_eq!(back, plain);
    }

    #[test]
    fn fingerprint_stable_for_same_content() {
        let cipher = ClipboardCipher::from_key_bytes([1u8; 32]);
        let a = cipher.fingerprint("id-1", b"same");
        let b = cipher.fingerprint("id-1", b"same");
        assert_eq!(a, b);
        assert_ne!(a, cipher.fingerprint("id-2", b"same"));
    }
}
