//! Client addresses and address ranges for the audit log. An IPv4 address and its
//! IPv4-mapped IPv6 form are the same client, so both match the same ranges.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::str::FromStr;

use serde::de::Error as DeError;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use specta::Type;

use crate::ParseError;

/// A client's IP address, IPv4 or IPv6, written as text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct IpAddress(IpAddr);

impl IpAddress {
    /// Wraps an address.
    pub fn new(addr: IpAddr) -> Self {
        Self(addr)
    }

    /// The address.
    pub fn addr(self) -> IpAddr {
        self.0
    }

    /// The address as 16 bytes. IPv4 addresses take their IPv4-mapped form, `::ffff:a.b.c.d`, so the same client has the same bytes however it is written.
    pub fn to_bytes16(self) -> [u8; 16] {
        match self.0 {
            IpAddr::V4(v4) => v4.to_ipv6_mapped().octets(),
            IpAddr::V6(v6) => v6.octets(),
        }
    }

    /// Parses an address such as `203.0.113.7` or `2001:db8::1`.
    pub fn parse(value: &str) -> Result<Self, ParseError> {
        value
            .parse::<IpAddr>()
            .map(Self)
            .map_err(|_| ParseError::new(format!("invalid IP address '{value}'")))
    }
}

impl fmt::Display for IpAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl FromStr for IpAddress {
    type Err = ParseError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl Type for IpAddress {
    fn definition(_types: &mut specta::Types) -> specta::datatype::DataType {
        specta::datatype::DataType::Primitive(specta::datatype::Primitive::str)
    }
}

impl Serialize for IpAddress {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0.to_string())
    }
}

impl<'de> Deserialize<'de> for IpAddress {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value).map_err(DeError::custom)
    }
}

/// An address range, such as `10.0.0.0/8`, or a single address. The network address is stored with its host bits cleared.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IpNet {
    network: IpAddr,
    prefix: u8,
}

impl IpNet {
    /// The range of `addr` with `prefix` leading bits, in its own family: at most 32 for IPv4 and 128 for IPv6.
    pub fn new(addr: IpAddr, prefix: u8) -> Result<Self, ParseError> {
        let length = full_length(addr);
        if prefix > length {
            return Err(ParseError::new(format!(
                "prefix /{prefix} is longer than the {length} bits of an address"
            )));
        }
        let masked = mask(IpAddress(addr).to_bytes16(), mapped_prefix(addr, prefix));
        let network = match addr {
            IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::new(
                masked[12], masked[13], masked[14], masked[15],
            )),
            IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::from(masked)),
        };
        Ok(Self { network, prefix })
    }

    /// Parses `addr` or `addr/prefix`.
    pub fn parse(value: &str) -> Result<Self, ParseError> {
        let (addr, prefix) = match value.split_once('/') {
            Some((addr, prefix)) => (addr, Some(prefix)),
            None => (value, None),
        };
        let invalid = || ParseError::new(format!("invalid address or range '{value}'"));
        let addr: IpAddr = addr.parse().map_err(|_| invalid())?;
        let prefix = match prefix {
            Some(prefix) => prefix.parse::<u8>().map_err(|_| invalid())?,
            None => full_length(addr),
        };
        Self::new(addr, prefix)
    }

    /// Whether `address` is inside the range. An IPv4 range contains the IPv4-mapped form of its addresses.
    pub fn contains(self, address: IpAddress) -> bool {
        let bits = mapped_prefix(self.network, self.prefix);
        mask(IpAddress(self.network).to_bytes16(), bits) == mask(address.to_bytes16(), bits)
    }

    /// The first and last of the 16 bytes an address in the range can have, as the audit log stores
    /// addresses. An address is in the range exactly when its bytes fall between them.
    pub fn bounds16(self) -> ([u8; 16], [u8; 16]) {
        let bits = mapped_prefix(self.network, self.prefix);
        let first = mask(IpAddress(self.network).to_bytes16(), bits);
        let keep = mask([0xff; 16], bits);
        let mut last = [0u8; 16];
        for (index, byte) in last.iter_mut().enumerate() {
            *byte = first[index] | !keep[index];
        }
        (first, last)
    }

    /// The network address.
    pub fn network(self) -> IpAddr {
        self.network
    }

    /// The number of leading bits the range fixes.
    pub fn prefix(self) -> u8 {
        self.prefix
    }
}

impl fmt::Display for IpNet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.prefix == full_length(self.network) {
            write!(f, "{}", self.network)
        } else {
            write!(f, "{}/{}", self.network, self.prefix)
        }
    }
}

impl FromStr for IpNet {
    type Err = ParseError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl Type for IpNet {
    fn definition(_types: &mut specta::Types) -> specta::datatype::DataType {
        specta::datatype::DataType::Primitive(specta::datatype::Primitive::str)
    }
}

impl Serialize for IpNet {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for IpNet {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value).map_err(DeError::custom)
    }
}

fn full_length(addr: IpAddr) -> u8 {
    match addr {
        IpAddr::V4(_) => 32,
        IpAddr::V6(_) => 128,
    }
}

fn mapped_prefix(addr: IpAddr, prefix: u8) -> u8 {
    match addr {
        IpAddr::V4(_) => 96 + prefix,
        IpAddr::V6(_) => prefix,
    }
}

fn mask(bytes: [u8; 16], bits: u8) -> [u8; 16] {
    let mut out = [0u8; 16];
    for (index, byte) in bytes.into_iter().enumerate() {
        let covered = usize::from(bits).saturating_sub(index * 8).min(8);
        let keep = if covered == 0 {
            0
        } else {
            0xffu8 << (8 - covered)
        };
        out[index] = byte & keep;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(bits: u128, v4: bool) -> IpAddr {
        if v4 {
            IpAddr::V4(Ipv4Addr::from(bits as u32))
        } else {
            IpAddr::V6(Ipv6Addr::from(bits))
        }
    }

    #[tear_pbt::test]
    fn an_address_matches_its_own_range_at_every_prefix_length(bits: u128, v4: bool) {
        let addr = address(bits, v4);
        let length = full_length(addr);
        let mapped = match addr {
            IpAddr::V4(v4) => IpAddress::new(IpAddr::V6(v4.to_ipv6_mapped())),
            IpAddr::V6(v6) => IpAddress::new(IpAddr::V6(v6)),
        };
        for prefix in 0..=length {
            let net = IpNet::new(addr, prefix).expect("prefix within the family");
            assert!(net.contains(IpAddress::new(addr)));
            assert!(net.contains(mapped));
        }
    }

    #[tear_pbt::test]
    fn a_range_prints_as_text_that_parses_back(bits: u128, v4: bool, prefix: u8) {
        let addr = address(bits, v4);
        let prefix = prefix % (full_length(addr) + 1);
        let net = IpNet::new(addr, prefix).expect("prefix within the family");
        assert_eq!(IpNet::parse(&net.to_string()), Ok(net));
    }

    #[tear_pbt::test]
    fn a_range_bounds_hold_exactly_the_addresses_it_contains(
        bits: u128,
        v4: bool,
        prefix: u8,
        other: u128,
        inside: bool,
    ) {
        let addr = address(bits, v4);
        let net =
            IpNet::new(addr, prefix % (full_length(addr) + 1)).expect("prefix within the family");
        let host_bits = u32::from(full_length(addr) - net.prefix());
        let host = if host_bits == 0 {
            0
        } else {
            u128::MAX >> (128 - host_bits)
        };
        let candidate = if inside {
            address(bits ^ (other & host), v4)
        } else {
            address(other, v4)
        };
        let (first, last) = net.bounds16();
        let bytes = IpAddress::new(candidate).to_bytes16();
        assert_eq!(
            first <= bytes && bytes <= last,
            net.contains(IpAddress::new(candidate))
        );
    }

    #[tear_pbt::test]
    fn a_range_excludes_an_address_that_differs_within_its_prefix(
        bits: u128,
        v4: bool,
        prefix: u8,
    ) {
        let addr = address(bits, v4);
        let length = full_length(addr);
        let prefix = prefix % length + 1;
        let net = IpNet::new(addr, prefix).expect("prefix within the family");
        let other = address(bits ^ (1u128 << (length - 1)), v4);
        assert!(!net.contains(IpAddress::new(other)));
    }
}
