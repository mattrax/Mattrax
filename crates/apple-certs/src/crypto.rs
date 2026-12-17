use sha1::Sha1;
use sha2::{Digest, Sha256, Sha384, Sha512};

use crate::ber;
use crate::{Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DigestAlg {
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}

impl DigestAlg {
    pub(crate) fn from_digest_oid(oids: &[u64]) -> Option<Self> {
        match oids {
            [1, 3, 14, 3, 2, 26] => Some(Self::Sha1),
            [2, 16, 840, 1, 101, 3, 4, 2, 1] => Some(Self::Sha256),
            [2, 16, 840, 1, 101, 3, 4, 2, 2] => Some(Self::Sha384),
            [2, 16, 840, 1, 101, 3, 4, 2, 3] => Some(Self::Sha512),
            _ => None,
        }
    }

    pub(crate) fn from_signature_oid(oids: &[u64]) -> Option<Self> {
        match oids {
            [1, 2, 840, 113549, 1, 1, 5] => Some(Self::Sha1),
            [1, 2, 840, 113549, 1, 1, 11] => Some(Self::Sha256),
            [1, 2, 840, 113549, 1, 1, 12] => Some(Self::Sha384),
            [1, 2, 840, 113549, 1, 1, 13] => Some(Self::Sha512),
            _ => None,
        }
    }

    pub(crate) fn digest(self, data: &[u8]) -> Vec<u8> {
        match self {
            Self::Sha1 => Sha1::digest(data).to_vec(),
            Self::Sha256 => Sha256::digest(data).to_vec(),
            Self::Sha384 => Sha384::digest(data).to_vec(),
            Self::Sha512 => Sha512::digest(data).to_vec(),
        }
    }

    pub(crate) fn digest_alg_id(self) -> Vec<u8> {
        let oid = match self {
            Self::Sha1 => "1.3.14.3.2.26",
            Self::Sha256 => "2.16.840.1.101.3.4.2.1",
            Self::Sha384 => "2.16.840.1.101.3.4.2.2",
            Self::Sha512 => "2.16.840.1.101.3.4.2.3",
        };
        let oid_der = ber::oid_from_str(oid).unwrap_or_default();
        ber::sequence(&[oid_der, ber::null()])
    }

    pub(crate) fn verify_rsa(
        self,
        key: &rsa::PublicKey,
        message: &[u8],
        signature: &[u8],
    ) -> Result<()> {
        let result = match self {
            Self::Sha1 => key.pkcs1v15_verify::<Sha1>(message, signature),
            Self::Sha256 => key.pkcs1v15_verify::<Sha256>(message, signature),
            Self::Sha384 => key.pkcs1v15_verify::<Sha384>(message, signature),
            Self::Sha512 => key.pkcs1v15_verify::<Sha512>(message, signature),
        };
        result.map_err(|err| Error::Crypto(format!("RSA signature verification failed: {err}")))
    }
}

pub(crate) fn sha256(data: &[u8]) -> Vec<u8> {
    Sha256::digest(data).to_vec()
}

pub(crate) fn sha1(data: &[u8]) -> Vec<u8> {
    Sha1::digest(data).to_vec()
}

pub(crate) fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[usize::from(byte >> 4)] as char);
        out.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    out
}

pub(crate) fn sha256_hex(data: &[u8]) -> String {
    hex_lower(&sha256(data))
}

pub(crate) fn parse_alg_id<'a>(
    tlv: &ber::Tlv<'a>,
) -> Result<(Vec<u64>, Option<ber::Tlv<'a>>)> {
    ber::expect_universal(tlv, true, 16)?;
    let children = ber::parse_children(tlv)?;
    let oid = children
        .first()
        .ok_or_else(|| Error::Der("empty AlgorithmIdentifier".into()))?;
    let oids = ber::decode_oid(oid)?;
    if children.len() > 2 {
        return Err(Error::Der("AlgorithmIdentifier has extra fields".into()));
    }
    let params = children.get(1).copied();
    Ok((oids, params))
}
