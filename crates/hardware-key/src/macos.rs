use std::ptr;

use core_foundation::base::{CFType, TCFType};
use core_foundation::boolean::CFBoolean;
use core_foundation::data::CFData;
use core_foundation::dictionary::CFDictionary;
use core_foundation::error::CFError;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use core_foundation_sys::base::{CFRelease, kCFAllocatorDefault};
use core_foundation_sys::error::CFErrorRef;
use core_foundation_sys::string::CFStringRef;
use security_framework_sys::access_control::{
    SecAccessControlCreateWithFlags, kSecAccessControlPrivateKeyUsage,
    kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
};
use security_framework_sys::base::SecKeyRef;
use security_framework_sys::item::{
    kSecAttrAccessControl, kSecAttrIsPermanent, kSecAttrKeyClass, kSecAttrKeyClassPrivate,
    kSecAttrKeySizeInBits, kSecAttrKeyType, kSecAttrKeyTypeECSECPrimeRandom, kSecAttrTokenID,
    kSecAttrTokenIDSecureEnclave, kSecPrivateKeyAttrs,
};
use security_framework_sys::key::{
    Algorithm, SecKeyCopyAttributes, SecKeyCopyExternalRepresentation, SecKeyCopyPublicKey,
    SecKeyCreateRandomKey, SecKeyCreateSignature, SecKeyCreateWithData,
};

use crate::{Created, Error, Protection};

pub const PROTECTION: Option<Protection> = Some(Protection::SecureEnclave);

const TOKEN_OBJECT_ID: &str = "toid";

struct Owned(SecKeyRef);

unsafe impl Send for Owned {}
unsafe impl Sync for Owned {}

impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0.cast()) };
    }
}

impl Owned {
    fn new(key: SecKeyRef, error: CFErrorRef, action: &str) -> Result<Self, String> {
        if key.is_null() {
            Err(describe(error, action))
        } else {
            Ok(Self(key))
        }
    }
}

pub struct Key {
    key: Owned,
}

impl Key {
    pub fn sign(&self, digest: &[u8; 32]) -> Result<[u8; 64], Error> {
        let data = CFData::from_buffer(digest);
        let mut error: CFErrorRef = ptr::null_mut();
        let signature = unsafe {
            SecKeyCreateSignature(
                self.key.0,
                Algorithm::ECDSASignatureDigestX962SHA256.into(),
                data.as_concrete_TypeRef(),
                &mut error,
            )
        };
        if signature.is_null() {
            return Err(Error::Failed(describe(
                error,
                "the Secure Enclave could not sign",
            )));
        }
        let signature = unsafe { CFData::wrap_under_create_rule(signature) };
        crate::signature_from_der(signature.bytes())
    }
}

pub fn delete(_reference: &[u8]) -> Result<(), Error> {
    Ok(())
}

fn attribute(name: CFStringRef) -> CFString {
    unsafe { CFString::wrap_under_get_rule(name) }
}

fn describe(error: CFErrorRef, action: &str) -> String {
    if error.is_null() {
        return action.to_owned();
    }
    let error = unsafe { CFError::wrap_under_create_rule(error) };
    format!("{action}: {} ({})", error.description(), error.code())
}

pub fn create(_seed: &[u8; 32]) -> Result<Created, Error> {
    let mut error: CFErrorRef = ptr::null_mut();
    let access = unsafe {
        SecAccessControlCreateWithFlags(
            kCFAllocatorDefault,
            kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly.cast(),
            kSecAccessControlPrivateKeyUsage,
            &mut error,
        )
    };
    if access.is_null() {
        return Err(Error::Unavailable(describe(
            error,
            "could not describe a Secure Enclave key",
        )));
    }
    let access = unsafe { CFType::wrap_under_create_rule(access.cast()) };
    let private = CFDictionary::from_CFType_pairs(&[
        (
            attribute(unsafe { kSecAttrIsPermanent }),
            CFBoolean::false_value().as_CFType(),
        ),
        (attribute(unsafe { kSecAttrAccessControl }), access),
    ]);
    let parameters = CFDictionary::from_CFType_pairs(&[
        (
            attribute(unsafe { kSecAttrKeyType }),
            attribute(unsafe { kSecAttrKeyTypeECSECPrimeRandom }).as_CFType(),
        ),
        (
            attribute(unsafe { kSecAttrKeySizeInBits }),
            CFNumber::from(256).as_CFType(),
        ),
        (
            attribute(unsafe { kSecAttrTokenID }),
            attribute(unsafe { kSecAttrTokenIDSecureEnclave }).as_CFType(),
        ),
        (
            attribute(unsafe { kSecPrivateKeyAttrs }),
            private.as_CFType(),
        ),
    ]);
    let key = unsafe { SecKeyCreateRandomKey(parameters.as_concrete_TypeRef(), &mut error) };
    let key = Owned::new(key, error, "the Secure Enclave could not create a key")
        .map_err(Error::Unavailable)?;
    let attributes: CFDictionary<CFString, CFType> =
        unsafe { CFDictionary::wrap_under_create_rule(SecKeyCopyAttributes(key.0)) };
    let reference = attributes
        .find(CFString::from_static_string(TOKEN_OBJECT_ID))
        .and_then(|value| value.downcast::<CFData>())
        .ok_or_else(|| Error::Unavailable("the Secure Enclave key has no token object".to_owned()))?
        .bytes()
        .to_vec();
    let public = public_key(&key).map_err(Error::Unavailable)?;
    Ok(Created {
        key: Key { key },
        reference,
        public,
    })
}

pub fn open(reference: &[u8]) -> Result<Created, Error> {
    let data = CFData::from_buffer(reference);
    let attributes = CFDictionary::from_CFType_pairs(&[
        (
            attribute(unsafe { kSecAttrKeyType }),
            attribute(unsafe { kSecAttrKeyTypeECSECPrimeRandom }).as_CFType(),
        ),
        (
            attribute(unsafe { kSecAttrKeyClass }),
            attribute(unsafe { kSecAttrKeyClassPrivate }).as_CFType(),
        ),
        (
            attribute(unsafe { kSecAttrTokenID }),
            attribute(unsafe { kSecAttrTokenIDSecureEnclave }).as_CFType(),
        ),
        (
            CFString::from_static_string(TOKEN_OBJECT_ID),
            data.as_CFType(),
        ),
    ]);
    let mut error: CFErrorRef = ptr::null_mut();
    let key = unsafe {
        SecKeyCreateWithData(
            data.as_concrete_TypeRef(),
            attributes.as_concrete_TypeRef(),
            &mut error,
        )
    };
    let key = Owned::new(key, error, "the Secure Enclave could not open the key")
        .map_err(Error::Failed)?;
    let public = public_key(&key).map_err(Error::Failed)?;
    Ok(Created {
        key: Key { key },
        reference: reference.to_vec(),
        public,
    })
}

fn public_key(key: &Owned) -> Result<[u8; 64], String> {
    let public = unsafe { SecKeyCopyPublicKey(key.0) };
    let public = Owned::new(
        public,
        ptr::null_mut(),
        "the Secure Enclave key has no public key",
    )?;
    let mut error: CFErrorRef = ptr::null_mut();
    let bytes = unsafe { SecKeyCopyExternalRepresentation(public.0, &mut error) };
    if bytes.is_null() {
        return Err(describe(error, "could not export the public key"));
    }
    let bytes = unsafe { CFData::wrap_under_create_rule(bytes) };
    match bytes.bytes() {
        [0x04, rest @ ..] if rest.len() == 64 => {
            let mut out = [0u8; 64];
            out.copy_from_slice(rest);
            Ok(out)
        }
        _ => Err("the public key is not an uncompressed P-256 point".to_owned()),
    }
}
