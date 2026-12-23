//! The few TPM 2.0 commands a DPoP key needs, marshalled by hand.
//!
//! The key is a primary key in the owner hierarchy. A primary key is derived
//! from the hierarchy's seed and its template, so a random `unique` value in
//! the template names a key that this TPM, and only this TPM, can derive
//! again. Nothing is stored in the TPM.

use std::fmt;
use std::io;

const ST_NO_SESSIONS: u16 = 0x8001;
const ST_SESSIONS: u16 = 0x8002;
const ST_HASHCHECK: u16 = 0x8024;
const CC_CREATE_PRIMARY: u32 = 0x0000_0131;
const CC_SIGN: u32 = 0x0000_015D;
const CC_FLUSH_CONTEXT: u32 = 0x0000_0165;
const RH_OWNER: u32 = 0x4000_0001;
const RH_NULL: u32 = 0x4000_0007;
const RS_PW: u32 = 0x4000_0009;
const ALG_ECC: u16 = 0x0023;
const ALG_SHA256: u16 = 0x000B;
const ALG_NULL: u16 = 0x0010;
const ALG_ECDSA: u16 = 0x0018;
const ECC_NIST_P256: u16 = 0x0003;
const FIXED_TPM: u32 = 1 << 1;
const FIXED_PARENT: u32 = 1 << 4;
const SENSITIVE_DATA_ORIGIN: u32 = 1 << 5;
const USER_WITH_AUTH: u32 = 1 << 6;
const NO_DA: u32 = 1 << 10;
const SIGN_ENCRYPT: u32 = 1 << 18;
const ATTRIBUTES: u32 =
    FIXED_TPM | FIXED_PARENT | SENSITIVE_DATA_ORIGIN | USER_WITH_AUTH | NO_DA | SIGN_ENCRYPT;

pub trait Transport {
    fn transact(&mut self, command: &[u8]) -> io::Result<Vec<u8>>;
}

#[derive(Debug)]
pub enum TpmError {
    Io(io::Error),
    Code(u32),
    Malformed(&'static str),
}

impl fmt::Display for TpmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "{error}"),
            Self::Code(code) => write!(f, "TPM response code 0x{code:03x}"),
            Self::Malformed(what) => write!(f, "malformed TPM response: {what}"),
        }
    }
}

pub struct Primary<T: Transport> {
    transport: T,
    handle: u32,
    public: [u8; 64],
}

impl<T: Transport> Primary<T> {
    pub fn create(mut transport: T, unique: &[u8; 32]) -> Result<Self, TpmError> {
        let mut params = Vec::new();
        put_u16(&mut params, 4);
        put_u16(&mut params, 0);
        put_u16(&mut params, 0);
        let template = template(unique);
        put_sized(&mut params, &template);
        put_u16(&mut params, 0);
        put_u32(&mut params, 0);
        let command = command(ST_SESSIONS, CC_CREATE_PRIMARY, &[RH_OWNER], &params);
        let response = transact(&mut transport, &command)?;
        let mut reader = Reader(&response);
        let handle = reader.u32()?;
        let parameters = reader.u32()?;
        let mut parameters = Reader(reader.take(parameters as usize)?);
        let public = read_public(&mut parameters)?;
        Ok(Self {
            transport,
            handle,
            public,
        })
    }

    pub fn public(&self) -> [u8; 64] {
        self.public
    }

    pub fn sign(&mut self, digest: &[u8; 32]) -> Result<([u8; 32], [u8; 32]), TpmError> {
        let mut params = Vec::new();
        put_sized(&mut params, digest);
        put_u16(&mut params, ALG_ECDSA);
        put_u16(&mut params, ALG_SHA256);
        put_u16(&mut params, ST_HASHCHECK);
        put_u32(&mut params, RH_NULL);
        put_u16(&mut params, 0);
        let command = command(ST_SESSIONS, CC_SIGN, &[self.handle], &params);
        let response = transact(&mut self.transport, &command)?;
        let mut reader = Reader(&response);
        let parameters = reader.u32()?;
        let mut parameters = Reader(reader.take(parameters as usize)?);
        if parameters.u16()? != ALG_ECDSA || parameters.u16()? != ALG_SHA256 {
            return Err(TpmError::Malformed("signature is not ECDSA with SHA-256"));
        }
        let r = scalar(parameters.sized()?)?;
        let s = scalar(parameters.sized()?)?;
        Ok((r, s))
    }
}

impl<T: Transport> Drop for Primary<T> {
    fn drop(&mut self) {
        let mut params = Vec::new();
        put_u32(&mut params, self.handle);
        let command = command(ST_NO_SESSIONS, CC_FLUSH_CONTEXT, &[], &params);
        let _ = transact(&mut self.transport, &command);
    }
}

fn template(unique: &[u8; 32]) -> Vec<u8> {
    let mut out = Vec::new();
    put_u16(&mut out, ALG_ECC);
    put_u16(&mut out, ALG_SHA256);
    put_u32(&mut out, ATTRIBUTES);
    put_u16(&mut out, 0);
    put_u16(&mut out, ALG_NULL);
    put_u16(&mut out, ALG_ECDSA);
    put_u16(&mut out, ALG_SHA256);
    put_u16(&mut out, ECC_NIST_P256);
    put_u16(&mut out, ALG_NULL);
    put_sized(&mut out, unique);
    put_u16(&mut out, 0);
    out
}

fn read_public(reader: &mut Reader<'_>) -> Result<[u8; 64], TpmError> {
    let mut public = Reader(reader.sized()?);
    if public.u16()? != ALG_ECC {
        return Err(TpmError::Malformed("key is not ECC"));
    }
    public.u16()?;
    public.u32()?;
    public.sized()?;
    if public.u16()? != ALG_NULL {
        public.u16()?;
        public.u16()?;
    }
    if public.u16()? != ALG_NULL {
        public.u16()?;
    }
    if public.u16()? != ECC_NIST_P256 {
        return Err(TpmError::Malformed("key is not on P-256"));
    }
    if public.u16()? != ALG_NULL {
        public.u16()?;
    }
    let x = scalar(public.sized()?)?;
    let y = scalar(public.sized()?)?;
    let mut out = [0u8; 64];
    out[..32].copy_from_slice(&x);
    out[32..].copy_from_slice(&y);
    Ok(out)
}

fn scalar(bytes: &[u8]) -> Result<[u8; 32], TpmError> {
    crate::left_pad(bytes).map_err(|_| TpmError::Malformed("value is longer than 32 bytes"))
}

fn command(tag: u16, code: u32, handles: &[u32], params: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    put_u16(&mut out, tag);
    put_u32(&mut out, 0);
    put_u32(&mut out, code);
    for handle in handles {
        put_u32(&mut out, *handle);
    }
    if tag == ST_SESSIONS {
        put_u32(&mut out, 9);
        put_u32(&mut out, RS_PW);
        put_u16(&mut out, 0);
        out.push(0);
        put_u16(&mut out, 0);
    }
    out.extend_from_slice(params);
    let size = u32::try_from(out.len()).unwrap_or(u32::MAX).to_be_bytes();
    out[2..6].copy_from_slice(&size);
    out
}

fn transact<T: Transport>(transport: &mut T, command: &[u8]) -> Result<Vec<u8>, TpmError> {
    let response = transport.transact(command).map_err(TpmError::Io)?;
    let mut reader = Reader(&response);
    reader.u16()?;
    let size = reader.u32()?;
    let code = reader.u32()?;
    if size as usize != response.len() {
        return Err(TpmError::Malformed("size does not match"));
    }
    if code != 0 {
        return Err(TpmError::Code(code));
    }
    Ok(reader.0.to_vec())
}

fn put_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn put_sized(out: &mut Vec<u8>, bytes: &[u8]) {
    put_u16(out, u16::try_from(bytes.len()).unwrap_or(u16::MAX));
    out.extend_from_slice(bytes);
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8], TpmError> {
        if self.0.len() < length {
            return Err(TpmError::Malformed("truncated"));
        }
        let (head, tail) = self.0.split_at(length);
        self.0 = tail;
        Ok(head)
    }

    fn u16(&mut self) -> Result<u16, TpmError> {
        let bytes = self.take(2)?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn u32(&mut self) -> Result<u32, TpmError> {
        let bytes = self.take(4)?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn sized(&mut self) -> Result<&'a [u8], TpmError> {
        let length = self.u16()?;
        self.take(length as usize)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "tests fail loudly")]

    use std::cell::RefCell;
    use std::io::{Read as _, Write as _};
    use std::net::TcpStream;
    use std::rc::Rc;

    use p256::ecdsa::signature::hazmat::{PrehashSigner as _, PrehashVerifier as _};
    use p256::ecdsa::{Signature, SigningKey, VerifyingKey};
    use sha2::{Digest as _, Sha256};

    use super::*;

    #[derive(Default)]
    struct State {
        keys: Vec<(u32, SigningKey)>,
        flushed: Vec<u32>,
    }

    #[derive(Clone, Default)]
    struct Fake(Rc<RefCell<State>>);

    fn respond(handles: &[u32], params: &[u8]) -> Vec<u8> {
        let mut body = Vec::new();
        for handle in handles {
            put_u32(&mut body, *handle);
        }
        put_u32(&mut body, u32::try_from(params.len()).unwrap());
        body.extend_from_slice(params);
        body.extend_from_slice(&[0, 0, 0, 0, 0]);
        let mut out = Vec::new();
        put_u16(&mut out, ST_SESSIONS);
        put_u32(&mut out, u32::try_from(10 + body.len()).unwrap());
        put_u32(&mut out, 0);
        out.extend_from_slice(&body);
        out
    }

    impl Transport for Fake {
        fn transact(&mut self, command: &[u8]) -> io::Result<Vec<u8>> {
            let mut state = self.0.borrow_mut();
            let mut reader = Reader(command);
            let tag = reader.u16().unwrap();
            assert_eq!(reader.u32().unwrap() as usize, command.len());
            let code = reader.u32().unwrap();
            match code {
                CC_CREATE_PRIMARY => {
                    assert_eq!(tag, ST_SESSIONS);
                    assert_eq!(reader.u32().unwrap(), RH_OWNER);
                    assert_eq!(reader.take(13).unwrap()[4..8], RS_PW.to_be_bytes());
                    reader.sized().unwrap();
                    let template = reader.sized().unwrap().to_vec();
                    let seed: [u8; 32] = Sha256::digest(&template).into();
                    let key = SigningKey::from_slice(&seed).unwrap();
                    let point = key.verifying_key().to_sec1_point(false);
                    let mut public = template[..template.len() - 36].to_vec();
                    put_sized(&mut public, point.x().unwrap());
                    put_sized(&mut public, point.y().unwrap());
                    let mut params = Vec::new();
                    put_sized(&mut params, &public);
                    let handle = 0x8000_0000 + u32::try_from(state.keys.len()).unwrap();
                    state.keys.push((handle, key));
                    Ok(respond(&[handle], &params))
                }
                CC_SIGN => {
                    let handle = reader.u32().unwrap();
                    reader.take(13).unwrap();
                    let digest = reader.sized().unwrap();
                    let key = &state.keys.iter().find(|(h, _)| *h == handle).unwrap().1;
                    let signature: Signature = key.sign_prehash(digest).unwrap();
                    let (r, s) = signature.split_bytes();
                    let mut params = Vec::new();
                    put_u16(&mut params, ALG_ECDSA);
                    put_u16(&mut params, ALG_SHA256);
                    put_sized(&mut params, &r);
                    put_sized(&mut params, &s);
                    Ok(respond(&[], &params))
                }
                CC_FLUSH_CONTEXT => {
                    assert_eq!(tag, ST_NO_SESSIONS);
                    state.flushed.push(reader.u32().unwrap());
                    Ok(vec![0x80, 0x01, 0, 0, 0, 10, 0, 0, 0, 0])
                }
                _ => panic!("unexpected command 0x{code:x}"),
            }
        }
    }

    fn check(primary: &mut Primary<impl Transport>, message: &[u8]) {
        let digest: [u8; 32] = Sha256::digest(message).into();
        let (r, s) = primary.sign(&digest).unwrap();
        let signature = crate::signature_from_scalars(&r, &s).unwrap();
        let mut sec1 = vec![0x04];
        sec1.extend_from_slice(&primary.public());
        VerifyingKey::from_sec1_bytes(&sec1)
            .unwrap()
            .verify_prehash(&digest, &Signature::from_slice(&signature).unwrap())
            .unwrap();
    }

    #[test]
    fn the_same_unique_value_derives_the_same_key_and_signatures_verify() {
        for seed in 1..=8u8 {
            let fake = Fake::default();
            let public = {
                let mut primary = Primary::create(fake.clone(), &[seed; 32]).unwrap();
                check(&mut primary, &[seed]);
                primary.public()
            };
            let again = Primary::create(fake.clone(), &[seed; 32]).unwrap();
            assert_eq!(again.public(), public);
            let other = Primary::create(fake.clone(), &[seed.wrapping_add(100); 32]).unwrap();
            assert_ne!(other.public(), public);
            drop(other);
            drop(again);
            assert_eq!(fake.0.borrow().flushed.len(), 3);
        }
    }

    struct Swtpm(TcpStream);

    impl Transport for Swtpm {
        fn transact(&mut self, command: &[u8]) -> io::Result<Vec<u8>> {
            self.0.write_all(command)?;
            let mut header = [0u8; 10];
            self.0.read_exact(&mut header)?;
            let size = u32::from_be_bytes([header[2], header[3], header[4], header[5]]) as usize;
            let mut response = header.to_vec();
            response.resize(size, 0);
            self.0.read_exact(&mut response[10..])?;
            Ok(response)
        }
    }

    #[test]
    #[ignore = "needs swtpm listening on 127.0.0.1:2321"]
    fn a_real_tpm_derives_the_same_key_and_signs() {
        let stream = TcpStream::connect("127.0.0.1:2321").unwrap();
        let connect = || Swtpm(stream.try_clone().unwrap());
        let mut primary = Primary::create(connect(), &[42; 32]).unwrap();
        check(&mut primary, b"mattrax");
        let public = primary.public();
        drop(primary);
        let mut again = Primary::create(connect(), &[42; 32]).unwrap();
        assert_eq!(again.public(), public);
        check(&mut again, b"again");
        let other = Primary::create(connect(), &[43; 32]).unwrap();
        assert_ne!(other.public(), public);
    }
}
