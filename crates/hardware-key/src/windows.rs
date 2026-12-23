use std::ptr;

use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_ECCPUBLIC_BLOB, BCRYPT_ECDSA_P256_ALGORITHM, BCRYPT_ECDSA_PUBLIC_P256_MAGIC,
    MS_PLATFORM_CRYPTO_PROVIDER, NCRYPT_SILENT_FLAG, NCryptCreatePersistedKey, NCryptDeleteKey,
    NCryptExportKey, NCryptFinalizeKey, NCryptFreeObject, NCryptOpenKey, NCryptOpenStorageProvider,
    NCryptSignHash,
};

use crate::{Created, Error, Protection};

pub const PROTECTION: Option<Protection> = Some(Protection::Tpm);

const NAME_PREFIX: &str = "mttx-dpop-";

struct Handle(usize);

impl Drop for Handle {
    fn drop(&mut self) {
        if self.0 != 0 {
            unsafe { NCryptFreeObject(self.0) };
        }
    }
}

pub struct Key {
    key: Handle,
    _provider: Handle,
}

impl Key {
    pub fn sign(&self, digest: &[u8; 32]) -> Result<[u8; 64], Error> {
        let mut signature = [0u8; 64];
        let mut written = 0u32;
        let status = unsafe {
            NCryptSignHash(
                self.key.0,
                ptr::null(),
                digest.as_ptr(),
                32,
                signature.as_mut_ptr(),
                64,
                &mut written,
                NCRYPT_SILENT_FLAG,
            )
        };
        check(status, "the TPM could not sign").map_err(Error::Failed)?;
        if written != 64 {
            return Err(Error::Failed(format!(
                "the TPM returned a {written}-byte signature"
            )));
        }
        let mut r = [0u8; 32];
        let mut s = [0u8; 32];
        r.copy_from_slice(&signature[..32]);
        s.copy_from_slice(&signature[32..]);
        crate::signature_from_scalars(&r, &s)
    }
}

pub fn delete(reference: &[u8]) -> Result<(), Error> {
    let mut created = open(reference)?;
    let key = std::mem::replace(&mut created.key.key.0, 0);
    let status = unsafe { NCryptDeleteKey(key, NCRYPT_SILENT_FLAG) };
    check(status, "the TPM could not delete the key").map_err(Error::Failed)
}

fn check(status: i32, action: &str) -> Result<(), String> {
    if status == 0 {
        Ok(())
    } else {
        Err(format!("{action} (0x{:08x})", status.cast_unsigned()))
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn provider() -> Result<Handle, Error> {
    let mut provider = Handle(0);
    let status =
        unsafe { NCryptOpenStorageProvider(&mut provider.0, MS_PLATFORM_CRYPTO_PROVIDER, 0) };
    check(
        status,
        "the Microsoft Platform Crypto Provider (TPM) is unavailable",
    )
    .map_err(Error::Unavailable)?;
    Ok(provider)
}

pub fn create(seed: &[u8; 32]) -> Result<Created, Error> {
    let provider = provider()?;
    let name: String = seed[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let name = format!("{NAME_PREFIX}{name}");
    let wide_name = wide(&name);
    let mut key = Handle(0);
    let status = unsafe {
        NCryptCreatePersistedKey(
            provider.0,
            &mut key.0,
            BCRYPT_ECDSA_P256_ALGORITHM,
            wide_name.as_ptr(),
            0,
            0,
        )
    };
    check(status, "the TPM could not create a key").map_err(Error::Unavailable)?;
    let status = unsafe { NCryptFinalizeKey(key.0, NCRYPT_SILENT_FLAG) };
    check(status, "the TPM could not finalise the key").map_err(Error::Unavailable)?;
    let key = Key {
        key,
        _provider: provider,
    };
    let public = public_key(&key).map_err(Error::Unavailable)?;
    Ok(Created {
        key,
        reference: name.into_bytes(),
        public,
    })
}

pub fn open(reference: &[u8]) -> Result<Created, Error> {
    let name = std::str::from_utf8(reference)
        .ok()
        .filter(|name| name.starts_with(NAME_PREFIX))
        .ok_or_else(|| Error::Failed("the stored TPM key name is invalid".to_owned()))?;
    let provider = provider()?;
    let wide_name = wide(name);
    let mut key = Handle(0);
    let status = unsafe {
        NCryptOpenKey(
            provider.0,
            &mut key.0,
            wide_name.as_ptr(),
            0,
            NCRYPT_SILENT_FLAG,
        )
    };
    check(status, "the TPM could not open the key").map_err(Error::Failed)?;
    let key = Key {
        key,
        _provider: provider,
    };
    let public = public_key(&key).map_err(Error::Failed)?;
    Ok(Created {
        key,
        reference: reference.to_vec(),
        public,
    })
}

fn public_key(key: &Key) -> Result<[u8; 64], String> {
    let mut blob = [0u8; 8 + 64];
    let mut written = 0u32;
    let status = unsafe {
        NCryptExportKey(
            key.key.0,
            0,
            BCRYPT_ECCPUBLIC_BLOB,
            ptr::null(),
            blob.as_mut_ptr(),
            u32::try_from(blob.len()).unwrap_or(u32::MAX),
            &mut written,
            NCRYPT_SILENT_FLAG,
        )
    };
    check(status, "could not export the public key")?;
    parse_public_blob(&blob[..usize::try_from(written).unwrap_or(0)])
}

fn parse_public_blob(blob: &[u8]) -> Result<[u8; 64], String> {
    let malformed = || "the TPM returned a malformed public key".to_owned();
    let magic = u32::from_le_bytes(
        blob.get(..4)
            .ok_or_else(malformed)?
            .try_into()
            .map_err(|_| malformed())?,
    );
    let length = u32::from_le_bytes(
        blob.get(4..8)
            .ok_or_else(malformed)?
            .try_into()
            .map_err(|_| malformed())?,
    );
    if magic != BCRYPT_ECDSA_PUBLIC_P256_MAGIC || length != 32 || blob.len() != 8 + 64 {
        return Err(malformed());
    }
    let mut out = [0u8; 64];
    out.copy_from_slice(&blob[8..]);
    Ok(out)
}
