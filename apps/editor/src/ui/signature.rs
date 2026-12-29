//! The signature of an Apple profile: the padlock that shows it, and its details.

use mttx_policy::{SignatureStatus, Signer};
use rune::{Color, El, col, icon, row};
use rune_kit::{IconButton, Kit, Popover};
use rune_theme_opencode::icons;

use crate::state::{Popup, State};
use crate::ui::ctx::Ctx;

impl State {
    fn signature_status(&self) -> Option<&SignatureStatus> {
        self.doc.as_ref().and_then(|doc| doc.signature.as_ref())
    }
    pub fn signature_control(&self, ctx: &mut Ctx) -> El {
        let s = self;
        let k = ctx.k;
        let status = s.signature_status();
        let tint = s.signature_tint(k, status);
        let button = IconButton::from_el_with(move |_| icon(&icons::LOCK, 16.0).color(tint))
            .help(s.signature_summary(status))
            .on_press(|s: &mut State| s.toggle_popup(Popup::Signature))
            .build(k);
        let body = s.signature_body(ctx);
        Popover::new("signature")
            .trigger(button)
            .title("Signature")
            .open(s.open_popup == Some(Popup::Signature))
            .on_close(|s: &mut State| s.close_popup())
            .min_width(320.0)
            .max_width(380.0)
            .child(body)
            .build(k, &mut *ctx.layer)
    }

    fn signature_body(&self, ctx: &mut Ctx) -> El {
        let s = self;
        let k = ctx.k;
        let mut list = col().w_full().gap(8.0);
        for (label, value) in s.signature_rows(s.signature_status()) {
            let value = if label == "Fingerprint" {
                s.mod_mono(k, value).wrap()
            } else {
                s.mod_label(k, value).wrap()
            };
            list = list.child(
                row()
                    .w_full()
                    .gap(12.0)
                    .items_start()
                    .child(s.mod_muted(k, label).w(72.0).shrink())
                    .child(value.grow(1.0).min_w(0.0)),
            );
        }
        if let Some(doc) = s.doc.as_ref()
            && doc.dirty
            && doc.signed
        {
            list = list
                .child(s.mod_hairline(k))
                .child(s.mod_faint(k, "Saving an edited signed profile removes its signature."));
        }
        list
    }
}

impl State {
    fn signature_tint(&self, k: &Kit, status: Option<&SignatureStatus>) -> Color {
        match status {
            None | Some(SignatureStatus::Unsigned) => k.c.icon_muted,
            Some(SignatureStatus::Valid(_)) => k.c.success.fg,
            Some(SignatureStatus::Untrusted { .. } | SignatureStatus::Expired(_)) => k.c.warning.fg,
            Some(SignatureStatus::Invalid { .. }) => k.c.danger.fg,
        }
    }
    fn signature_summary(&self, status: Option<&SignatureStatus>) -> String {
        match status {
            None | Some(SignatureStatus::Unsigned) => "Unsigned".to_owned(),
            Some(SignatureStatus::Valid(signer)) => format!("Signed by {}", signer.subject),
            Some(SignatureStatus::Untrusted { signer, .. }) => {
                format!("Untrusted: {}", signer.subject)
            }
            Some(SignatureStatus::Expired(signer)) => format!("Expired: {}", signer.subject),
            Some(SignatureStatus::Invalid { .. }) => "Invalid signature".to_owned(),
        }
    }
    fn signature_rows(&self, status: Option<&SignatureStatus>) -> Vec<(&'static str, String)> {
        let s = self;
        match status {
            None | Some(SignatureStatus::Unsigned) => {
                vec![("Status", "This profile is not signed.".to_owned())]
            }
            Some(SignatureStatus::Valid(signer)) => {
                s.signature_signer_rows(signer, "Valid and trusted".to_owned())
            }
            Some(SignatureStatus::Untrusted { signer, reason }) => {
                s.signature_signer_rows(signer, format!("Not trusted: {reason}"))
            }
            Some(SignatureStatus::Expired(signer)) => s.signature_signer_rows(
                signer,
                "A certificate has expired or is not yet valid.".to_owned(),
            ),
            Some(SignatureStatus::Invalid { reason }) => {
                vec![("Status", format!("Invalid: {reason}"))]
            }
        }
    }
    fn signature_signer_rows(
        &self,
        signer: &Signer,
        status: String,
    ) -> Vec<(&'static str, String)> {
        let s = self;
        vec![
            ("Status", status),
            ("Signer", signer.subject.clone()),
            ("Issuer", signer.issuer.clone()),
            (
                "Valid",
                format!(
                    "{} to {}",
                    s.signature_date(signer.not_before),
                    s.signature_date(signer.not_after)
                ),
            ),
            ("Fingerprint", signer.fingerprint_sha256.clone()),
            ("Chain", signer.chain.join(" → ")),
        ]
    }
    /// The UTC calendar date of Unix `seconds`, as `YYYY-MM-DD`.
    fn signature_date(&self, seconds: i64) -> String {
        let days = seconds.div_euclid(86_400) + 719_468;
        let era = days.div_euclid(146_097);
        let day_of_era = days - era * 146_097;
        let year_of_era =
            (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let month_index = (5 * day_of_year + 2) / 153;
        let day = day_of_year - (153 * month_index + 2) / 5 + 1;
        let month = if month_index < 10 {
            month_index + 3
        } else {
            month_index - 9
        };
        let year = year_of_era + era * 400 + i64::from(month <= 2);
        format!("{year:04}-{month:02}-{day:02}")
    }
}
