//! The Mattrax email layout and the templates Mattrax Cloud sends, ported from
//! the Services Worker (`apps/landing/src/services/email-layout.ts` and
//! `templates.ts`). Output must match the Worker byte for byte; the shared
//! fixtures in `tests/fixtures/email` check both sides.

use serde_json::{Value, json};

/// One email Mattrax sends about a tenant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Template {
    LoginCode { code: String },
    CloudDeviceLimit { active_devices: u32 },
    ApnsCertificateExpiring { expires_at: i64 },
}

impl Template {
    /// The Services template ID.
    pub(crate) fn id(&self) -> &'static str {
        match self {
            Self::LoginCode { .. } => "login_code",
            Self::CloudDeviceLimit { .. } => "cloud_device_limit",
            Self::ApnsCertificateExpiring { .. } => "apns_certificate_expiring",
        }
    }

    /// The Services template params.
    pub(crate) fn params(&self) -> Value {
        match self {
            Self::LoginCode { code } => json!({ "code": code }),
            Self::CloudDeviceLimit { active_devices } => {
                json!({ "active_devices": active_devices })
            }
            Self::ApnsCertificateExpiring { expires_at } => json!({ "expires_at": expires_at }),
        }
    }

    /// Rebuild a template from its Services ID and params.
    pub(crate) fn from_parts(id: &str, params: &Value) -> Option<Self> {
        match id {
            "login_code" => {
                let code = params.get("code")?.as_str()?;
                let valid = (4..=16).contains(&code.len())
                    && code
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
                valid.then(|| Self::LoginCode {
                    code: code.to_owned(),
                })
            }
            "cloud_device_limit" => {
                let active_devices = u32::try_from(params.get("active_devices")?.as_u64()?).ok()?;
                (active_devices > 0).then_some(Self::CloudDeviceLimit { active_devices })
            }
            "apns_certificate_expiring" => Some(Self::ApnsCertificateExpiring {
                expires_at: params.get("expires_at")?.as_i64()?,
            }),
            _ => None,
        }
    }

    /// Render the template as a Mattrax Cloud tenant's email.
    pub(crate) fn render(&self, tenant_name: &str, server_origin: &str) -> RenderedEmail {
        let host = host_of(server_origin);
        let footer = [format!("Sent by Mattrax Cloud for {tenant_name}.")];
        match self {
            Self::LoginCode { code } => render(&Content {
                subject: "Your Mattrax sign-in code",
                preview: &format!("Use this code to sign in to {tenant_name}."),
                heading: "Your sign-in code",
                intro: &[format!("Use this code to sign in to {tenant_name} at {host}.")],
                code: Some(code),
                body: &[
                    "It expires soon and works once. If you did not try to sign in, you can ignore this email."
                        .to_owned(),
                ],
                footer: &footer,
            }),
            Self::CloudDeviceLimit { active_devices } => render(&Content {
                subject: "Your Mattrax Cloud tenant has more than 5 active devices",
                preview: &format!("{active_devices} active devices this billing period."),
                heading: "More than 5 active devices",
                intro: &[
                    format!(
                        "{tenant_name} at {host} has {active_devices} active devices this billing period."
                    ),
                    "The first 5 active devices on a Mattrax Cloud tenant are free. Each additional device costs $3 per month."
                        .to_owned(),
                ],
                code: None,
                body: &[
                    "Add billing in Mattrax Cloud to cover devices beyond the free tier. Devices are never blocked from enrolling."
                        .to_owned(),
                ],
                footer: &footer,
            }),
            Self::ApnsCertificateExpiring { expires_at } => {
                let date = iso_date(*expires_at);
                render(&Content {
                    subject: "Your Apple push certificate expires soon",
                    preview: &format!("It expires on {date}."),
                    heading: "Your Apple push certificate expires soon",
                    intro: &[
                        format!(
                            "The Apple push (APNs) certificate for {tenant_name} expires on {date}."
                        ),
                        "Apple devices stop receiving management commands once it expires."
                            .to_owned(),
                    ],
                    code: None,
                    body: &[format!(
                        "Renew it from the same Apple ID that created it, using your Mattrax server at {host}."
                    )],
                    footer: &footer,
                })
            }
        }
    }
}

/// A rendered email, as the Worker's `renderEmail` returns it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RenderedEmail {
    pub subject: String,
    pub text: String,
    pub html: String,
}

struct Content<'a> {
    subject: &'a str,
    preview: &'a str,
    heading: &'a str,
    intro: &'a [String],
    code: Option<&'a str>,
    body: &'a [String],
    footer: &'a [String],
}

const FONT: &str = "-apple-system,BlinkMacSystemFont,'Segoe UI',Helvetica,Arial,sans-serif";
const MONO: &str = "ui-monospace,SFMono-Regular,Menlo,Consolas,monospace";

fn render(content: &Content<'_>) -> RenderedEmail {
    RenderedEmail {
        subject: content.subject.to_owned(),
        text: text_for(content),
        html: html_for(content),
    }
}

fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn push_paragraph(out: &mut String, text: &str, style: &str) {
    out.push_str(r#"<p style="margin:0 0 16px;font-size:15px;line-height:24px;color:#3f3f3a;"#);
    out.push_str(style);
    out.push_str(r#"">"#);
    out.push_str(&escape(text));
    out.push_str("</p>");
}

fn push_code(out: &mut String, code: &str) {
    out.push_str(r#"<table role="presentation" width="100%" cellpadding="0" cellspacing="0" style="margin:8px 0 24px">
        <tr><td align="center" class="code" style="background:#f6f6f3;border:1px solid #e5e5df;border-radius:10px;padding:20px 12px;font-family:"#);
    out.push_str(MONO);
    out.push_str(
        r#";font-size:32px;line-height:40px;font-weight:600;letter-spacing:6px;color:#141413">"#,
    );
    out.push_str(&escape(code));
    out.push_str(
        r#"</td></tr>
      </table>"#,
    );
}

fn html_for(content: &Content<'_>) -> String {
    let mut out = String::with_capacity(4096);
    out.push_str(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="color-scheme" content="light dark">
<meta name="supported-color-schemes" content="light dark">
<title>"#,
    );
    out.push_str(&escape(content.subject));
    out.push_str(r#"</title>
<style>
  @media (prefers-color-scheme: dark) {
    body, .page { background:#111110 !important; }
    .card { background:#1b1b19 !important; border-color:#2e2e2b !important; }
    .card p, .card h1 { color:#d8d8d2 !important; }
    .card h1, .wordmark { color:#f4f4f0 !important; }
    .code { background:#111110 !important; border-color:#2e2e2b !important; color:#f4f4f0 !important; }
    .notice { background:#2a2214 !important; border-color:#4d3c1c !important; }
    .notice-title { color:#f0c46b !important; }
    .notice-body { color:#e6d6b5 !important; }
    .footer p { color:#8a8a84 !important; }
  }
</style>
</head>
<body style="margin:0;padding:0;background:#f6f6f3">
<div style="display:none;max-height:0;overflow:hidden;opacity:0">"#);
    out.push_str(&escape(content.preview));
    out.push_str(r#"&#8199;&#65279;&#847;&#8199;&#65279;&#847;&#8199;&#65279;&#847;</div>
<table role="presentation" width="100%" cellpadding="0" cellspacing="0" class="page" style="background:#f6f6f3">
  <tr><td align="center" style="padding:32px 16px">
    <table role="presentation" width="100%" cellpadding="0" cellspacing="0" style="max-width:480px">
      "#);
    out.push_str(r#"
      <tr><td class="card" style="background:#ffffff;border:1px solid #e5e5df;border-radius:12px;padding:32px;font-family:"#);
    out.push_str(FONT);
    out.push_str(r#"">
        <p class="wordmark" style="margin:0 0 28px;font-size:15px;line-height:20px;font-weight:800;letter-spacing:1.5px;color:#141413">MATTRAX</p>
        <h1 style="margin:0 0 12px;font-size:22px;line-height:30px;font-weight:600;letter-spacing:-0.2px;color:#141413">"#);
    out.push_str(&escape(content.heading));
    out.push_str(
        r#"</h1>
        "#,
    );
    for text in content.intro {
        push_paragraph(&mut out, text, "");
    }
    out.push_str(
        r#"
        "#,
    );
    if let Some(code) = content.code {
        push_code(&mut out, code);
    }
    out.push_str(
        r#"
        "#,
    );
    out.push_str(
        r#"
        "#,
    );
    for text in content.body {
        push_paragraph(
            &mut out,
            text,
            "font-size:14px;line-height:22px;color:#6b6b66",
        );
    }
    out.push_str(
        r#"
      </td></tr>
      <tr><td class="footer" style="padding:20px 8px 0;font-family:"#,
    );
    out.push_str(FONT);
    out.push_str(
        r#"">
        "#,
    );
    for text in content.footer {
        out.push_str(r#"<p style="margin:0 0 6px;font-size:12px;line-height:18px;color:#8a8a84;text-align:center">"#);
        out.push_str(&escape(text));
        out.push_str("</p>");
    }
    out.push_str(
        r#"
      </td></tr>
    </table>
  </td></tr>
</table>
</body>
</html>"#,
    );
    out
}

fn text_for(content: &Content<'_>) -> String {
    let mut blocks: Vec<&str> = vec![content.heading];
    blocks.extend(content.intro.iter().map(String::as_str));
    if let Some(code) = content.code {
        blocks.push(code);
    }
    blocks.extend(content.body.iter().map(String::as_str));
    blocks.push("--");
    let footer = content.footer.join("\n");
    blocks.push(&footer);
    format!("{}\n", blocks.join("\n\n"))
}

/// `new URL(origin).host`, or the origin itself when it is not a URL.
fn host_of(origin: &str) -> String {
    match url::Url::parse(origin) {
        Ok(url) => match (url.host_str(), url.port()) {
            (Some(host), Some(port)) => format!("{host}:{port}"),
            (Some(host), None) => host.to_owned(),
            (None, _) => String::new(),
        },
        Err(_) => origin.to_owned(),
    }
}

/// `YYYY-MM-DD` in UTC for Unix seconds.
pub(crate) fn iso_date(unix_seconds: i64) -> String {
    let days = unix_seconds.div_euclid(86_400);
    // Civil date from Unix days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// The fixtures are written by the Worker's `templates.test.ts`.
    #[test]
    fn matches_the_worker_fixtures() {
        for fixture in [
            include_str!("../../tests/fixtures/email/login_code.json"),
            include_str!("../../tests/fixtures/email/cloud_device_limit.json"),
            include_str!("../../tests/fixtures/email/apns_certificate_expiring.json"),
        ] {
            let fixture: Value = serde_json::from_str(fixture).unwrap();
            let id = fixture["template_id"].as_str().unwrap();
            let template = Template::from_parts(id, &fixture["params"]).unwrap();
            assert_eq!(template.id(), id);
            assert_eq!(template.params(), fixture["params"]);
            let rendered = template.render(
                fixture["tenant_name"].as_str().unwrap(),
                fixture["server_origin"].as_str().unwrap(),
            );
            assert_eq!(
                super::super::route::CLOUD_SENDER,
                fixture["from"],
                "{id} sender"
            );
            assert_eq!(rendered.subject, fixture["subject"], "{id} subject");
            assert_eq!(rendered.text, fixture["text"], "{id} text");
            assert_eq!(rendered.html, fixture["html"], "{id} html");
        }
    }
}
