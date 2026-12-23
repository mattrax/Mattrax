use std::fs::{File, OpenOptions};
use std::io::{self, Read as _, Write as _};

use crate::tpm::{self, Primary, Transport};
use crate::{Created, Error, Protection};

pub const PROTECTION: Option<Protection> = Some(Protection::Tpm);

const DEVICE: &str = "/dev/tpmrm0";

struct Device(File);

impl Transport for Device {
    fn transact(&mut self, command: &[u8]) -> io::Result<Vec<u8>> {
        self.0.write_all(command)?;
        let mut response = vec![0u8; 4096];
        let read = self.0.read(&mut response)?;
        response.truncate(read);
        Ok(response)
    }
}

#[expect(
    clippy::disallowed_types,
    reason = "the TPM connection is a blocking device, never held across an await"
)]
type Lock<T> = std::sync::Mutex<T>;

pub struct Key {
    primary: Lock<Primary<Device>>,
}

impl Key {
    pub fn sign(&self, digest: &[u8; 32]) -> Result<[u8; 64], Error> {
        let mut primary = self
            .primary
            .lock()
            .map_err(|_| Error::Failed("the TPM connection was poisoned".to_owned()))?;
        let (r, s) = primary
            .sign(digest)
            .map_err(|error| Error::Failed(format!("the TPM could not sign: {error}")))?;
        crate::signature_from_scalars(&r, &s)
    }
}

pub fn delete(_reference: &[u8]) -> Result<(), Error> {
    Ok(())
}

fn connect() -> Result<Device, Error> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(DEVICE)
        .map(Device)
        .map_err(|error| {
            Error::Unavailable(match error.kind() {
                io::ErrorKind::NotFound => format!("no TPM resource manager at {DEVICE}"),
                io::ErrorKind::PermissionDenied => format!(
                    "no permission to use the TPM at {DEVICE}; add yourself to the group that owns it (often tss)"
                ),
                _ => format!("could not open {DEVICE}: {error}"),
            })
        })
}

fn load(unique: &[u8; 32]) -> Result<Created, String> {
    let device = connect().map_err(|error| error.to_string())?;
    let primary = Primary::create(device, unique)
        .map_err(|error: tpm::TpmError| format!("the TPM could not derive the key: {error}"))?;
    let public = primary.public();
    Ok(Created {
        key: Key {
            primary: Lock::new(primary),
        },
        reference: unique.to_vec(),
        public,
    })
}

pub fn create(seed: &[u8; 32]) -> Result<Created, Error> {
    load(seed).map_err(Error::Unavailable)
}

pub fn open(reference: &[u8]) -> Result<Created, Error> {
    let unique: [u8; 32] = reference
        .try_into()
        .map_err(|_| Error::Failed("the stored TPM key reference is invalid".to_owned()))?;
    load(&unique).map_err(Error::Failed)
}
