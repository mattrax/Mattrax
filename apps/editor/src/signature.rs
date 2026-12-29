//! The signature padlock of an Apple profile, and its details.

use mttx_policy::{SignatureStatus, Signer};
use rune::tok::type_;
use rune::{El, col, text};
use rune_kit::{Button, ButtonVariant};

use crate::state::State;
use crate::view::Ctx;

fn status(s: &State) -> Option<&SignatureStatus> {
    s.doc.as_ref().and_then(|doc| doc.signature.as_ref())
}

pub fn padlock(s: &State, ctx: &mut Ctx) -> El {
    let label = match status(s) {
        None | Some(SignatureStatus::Unsigned) => "Unsigned".to_owned(),
        Some(SignatureStatus::Valid(signer)) => format!("Signed by {}", signer.subject),
        Some(SignatureStatus::Untrusted { signer, .. }) => format!("Untrusted: {}", signer.subject),
        Some(SignatureStatus::Expired(signer)) => format!("Expired: {}", signer.subject),
        Some(SignatureStatus::Invalid { .. }) => "Invalid signature".to_owned(),
    };
    Button::new(label)
        .variant(ButtonVariant::Ghost)
        .on_press(|s: &mut State| s.toggle_popup(crate::state::Popup::Signature))
        .build(ctx.k)
}

pub fn panel(s: &State, ctx: &mut Ctx) -> El {
    let t = ctx.t;
    let mut lines: Vec<String> = Vec::new();
    match status(s) {
        None | Some(SignatureStatus::Unsigned) => {
            lines.push("This profile is not signed.".to_owned())
        }
        Some(SignatureStatus::Valid(signer)) => lines.extend(details(signer)),
        Some(SignatureStatus::Untrusted { signer, reason }) => {
            lines.extend(details(signer));
            lines.push(format!("Not trusted: {reason}"));
        }
        Some(SignatureStatus::Expired(signer)) => {
            lines.extend(details(signer));
            lines.push("A certificate has expired or is not yet valid.".to_owned());
        }
        Some(SignatureStatus::Invalid { reason }) => lines.push(format!("Invalid: {reason}")),
    }
    let mut panel = col()
        .w_full()
        .gap(4.0)
        .padding(12.0)
        .fill(t.card)
        .border(1.0, t.card_border);
    for line in lines {
        panel = panel.child(text(line).font(type_::BODY).color(t.text));
    }
    panel
}

fn details(signer: &Signer) -> Vec<String> {
    vec![
        format!("Signer: {}", signer.subject),
        format!("Issuer: {}", signer.issuer),
        format!(
            "Valid: {} to {}",
            date(signer.not_before),
            date(signer.not_after)
        ),
        format!("Fingerprint (SHA-256): {}", signer.fingerprint_sha256),
        format!("Chain: {}", signer.chain.join(" → ")),
    ]
}

/// The UTC calendar date of Unix `seconds`, as `YYYY-MM-DD`.
fn date(seconds: i64) -> String {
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
