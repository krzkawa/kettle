//! Downloading game files from Steam's content servers.

pub mod cdn;
pub mod chunk;
pub mod install;
pub mod manifest;

use aes::Aes256;
use aes::cipher::generic_array::GenericArray;
use aes::cipher::{BlockDecrypt, BlockDecryptMut, KeyInit, KeyIvInit, block_padding::Pkcs7};
use anyhow::{Result, anyhow, bail};

pub type DepotKey = [u8; 32];

/// Steam's symmetric scheme: the first block is the IV encrypted with AES-ECB,
/// the rest is AES-CBC.
pub(crate) fn decrypt(data: &[u8], key: &DepotKey) -> Result<Vec<u8>> {
    let Some((iv, body)) = data.split_at_checked(16) else {
        bail!("encrypted data is too short");
    };
    let mut iv = *GenericArray::from_slice(iv);
    Aes256::new(key.into()).decrypt_block(&mut iv);
    cbc::Decryptor::<Aes256>::new(key.into(), &iv)
        .decrypt_padded_vec_mut::<Pkcs7>(body)
        .map_err(|_| anyhow!("could not decrypt content with this depot key"))
}

#[cfg(test)]
pub(crate) fn encrypt(data: &[u8], key: &DepotKey) -> Vec<u8> {
    use aes::cipher::{BlockEncrypt, BlockEncryptMut};
    let iv = [7u8; 16];
    let mut out = *GenericArray::from_slice(&iv);
    Aes256::new(key.into()).encrypt_block(&mut out);
    let mut out = out.to_vec();
    out.extend(
        cbc::Encryptor::<Aes256>::new(key.into(), &iv.into()).encrypt_padded_vec_mut::<Pkcs7>(data),
    );
    out
}
