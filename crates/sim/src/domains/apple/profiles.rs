use apple_certs::Certificate;
use bytes::Bytes;
use serde_json::Value;

use crate::base::config::PUBLIC_URL;
use crate::base::failure::Failure;

/// A raw response from a device-facing route.
pub(crate) struct Raw {
    pub(crate) status: u16,
    pub(crate) body: Bytes,
}

impl Raw {
    pub(crate) fn code(&self) -> Option<String> {
        serde_json::from_slice::<Value>(&self.body)
            .ok()?
            .get("code")?
            .as_str()
            .map(str::to_owned)
    }

    pub(crate) fn describe(&self) -> String {
        format!("{} {}", self.status, String::from_utf8_lossy(&self.body))
    }
}

pub(super) fn plist_xml(entries: Vec<(&str, plist::Value)>) -> Vec<u8> {
    let mut dict = plist::Dictionary::new();
    for (key, value) in entries {
        dict.insert(key.to_owned(), value);
    }
    let mut out = Vec::new();
    plist::to_writer_xml(&mut out, &plist::Value::Dictionary(dict))
        .expect("a dictionary of strings encodes as a plist");
    out
}

pub(super) fn text(value: &str) -> plist::Value {
    plist::Value::String(value.to_owned())
}

pub(super) fn der(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag, content.len() as u8];
    out.extend_from_slice(content);
    out
}

/// The content of a short DER value.
pub(super) fn der_content(value: &[u8]) -> Option<&[u8]> {
    let len = *value.get(1)? as usize;
    if len & 0x80 != 0 {
        return None;
    }
    value.get(2..2 + len)
}

/// A signed profile's plist and the certificate that signed it.
pub(super) fn open_profile(signed: &[u8]) -> Result<(plist::Dictionary, Certificate), Failure> {
    let parsed = apple_certs::cms_parse_signed_data(signed)
        .map_err(|error| Failure::new("apple-enrollment", format!("profile signature: {error}")))?;
    let content = parsed
        .content
        .ok_or_else(|| Failure::new("apple-enrollment", "the profile has no content"))?;
    let signer = parsed
        .signer_certificate
        .ok_or_else(|| Failure::new("apple-enrollment", "the profile has no signer"))?;
    let dict = plist::from_bytes::<plist::Value>(&content)
        .ok()
        .and_then(plist::Value::into_dictionary)
        .ok_or_else(|| Failure::new("apple-enrollment", "the profile is not a plist dictionary"))?;
    Ok((dict, signer))
}

pub(super) fn string_in(dict: &plist::Dictionary, key: &str) -> Result<String, Failure> {
    dict.get(key)
        .and_then(plist::Value::as_string)
        .map(str::to_owned)
        .ok_or_else(|| Failure::new("apple-enrollment", format!("the profile has no {key}")))
}

/// The Profile Service URL (without the origin) and its challenge.
pub(super) fn profile_service(signed: &[u8]) -> Result<(String, String), Failure> {
    let (dict, _) = open_profile(signed)?;
    let content = dict
        .get("PayloadContent")
        .and_then(plist::Value::as_dictionary)
        .ok_or_else(|| Failure::new("apple-enrollment", "the profile service has no content"))?;
    let url = string_in(content, "URL")?;
    let path = url.strip_prefix(PUBLIC_URL).unwrap_or(&url).to_owned();
    Ok((path, string_in(content, "Challenge")?))
}

/// What a device needs from an enrollment profile: the SCEP path and challenge,
/// and the CA that signed the profile, which SCEP requests are encrypted to.
pub(super) struct EnrollmentProfile {
    pub(super) scep_path: String,
    pub(super) challenge: String,
    pub(super) ca: Certificate,
}

pub(super) fn enrollment_profile(signed: &[u8]) -> Result<EnrollmentProfile, Failure> {
    let (dict, ca) = open_profile(signed)?;
    let scep = dict
        .get("PayloadContent")
        .and_then(plist::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(plist::Value::as_dictionary)
        .find(|payload| {
            payload.get("PayloadType").and_then(plist::Value::as_string)
                == Some("com.apple.security.scep")
        })
        .ok_or_else(|| Failure::new("apple-enrollment", "the profile has no SCEP payload"))?;
    let url = string_in(scep, "URL")?;
    Ok(EnrollmentProfile {
        scep_path: url.strip_prefix(PUBLIC_URL).unwrap_or(&url).to_owned(),
        challenge: string_in(scep, "Challenge")?,
        ca,
    })
}

/// A command the server sent a device.
pub(super) struct Command {
    pub(super) uuid: String,
    pub(super) request_type: String,
}

pub(super) fn parse_command(body: &[u8]) -> Result<Command, Failure> {
    let dict = plist::from_bytes::<plist::Value>(body)
        .ok()
        .and_then(plist::Value::into_dictionary)
        .ok_or_else(|| {
            Failure::new(
                "apple-check-in",
                format!(
                    "a check-in reply isn't a command: {}",
                    String::from_utf8_lossy(body)
                ),
            )
        })?;
    let uuid = dict
        .get("CommandUUID")
        .and_then(plist::Value::as_string)
        .map(str::to_owned);
    let request_type = dict
        .get("Command")
        .and_then(plist::Value::as_dictionary)
        .and_then(|command| command.get("RequestType"))
        .and_then(plist::Value::as_string)
        .map(str::to_owned);
    match (uuid, request_type) {
        (Some(uuid), Some(request_type)) => Ok(Command { uuid, request_type }),
        _ => Err(Failure::new(
            "apple-check-in",
            "a command has no CommandUUID or RequestType",
        )),
    }
}

pub(super) fn expect_raw(reply: &Raw, property: &'static str) -> Result<(), Failure> {
    if reply.status == 200 {
        Ok(())
    } else {
        Err(Failure::new(
            property,
            format!("status {}", reply.describe()),
        ))
    }
}
