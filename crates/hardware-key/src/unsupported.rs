use crate::{Created, Error, Protection};

pub const PROTECTION: Option<Protection> = None;

pub enum Key {}

impl Key {
    pub fn sign(&self, _digest: &[u8; 32]) -> Result<[u8; 64], Error> {
        match *self {}
    }
}

pub fn create(_seed: &[u8; 32]) -> Result<Created, Error> {
    Err(crate::no_hardware())
}

pub fn open(_reference: &[u8]) -> Result<Created, Error> {
    Err(crate::no_hardware())
}

pub fn delete(_reference: &[u8]) -> Result<(), Error> {
    Err(crate::no_hardware())
}
