//! Fakes for the external systems Mattrax talks to: an HTTP egress, Cloud
//! Services, an OpenID Connect issuer, a SAML identity provider and the public web.

pub(crate) mod cloud;
pub(crate) mod fake_http;
pub(crate) mod oidc;
pub(crate) mod saml;
pub(crate) mod web;
