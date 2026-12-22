//! Where tenant email goes. Callers pick a template and a recipient; this
//! module picks the transport:
//!
//! - Amazon SES directly, in Mattrax Cloud, with the EC2 instance role;
//! - otherwise Mattrax Services, which sends for linked tenants.
//!
//! Mattrax Cloud sends the same templates from the same sender as the Services
//! Worker sends for hosted tenants. It only skips the hop from EC2 through
//! Cloudflare back to SES.


use mttx_depot::{ServiceOutboxRow, ServiceOutboxState};
use mttx_domain::{Email, Tenant};

use super::templates::Template;
use crate::services::{self, EmailPayload};
use crate::state::ApiState;

/// Who Mattrax Cloud email is from, as the Worker's `MATTRAX_SENDER`.
pub(crate) const CLOUD_SENDER: &str = "Mattrax <hello@mattrax.app>";

/// Send a queued email row through SES.
pub(crate) async fn deliver_queued(
    state: &ApiState,
    ses: &mttx_aws::Ses,
    mut row: ServiceOutboxRow,
) -> Result<(), String> {
    let now = state.now();
    let outcome = deliver(state, ses, &mut row).await;
    match outcome {
        Delivery::Sent(message_id) => {
            row.state = ServiceOutboxState::Done;
            row.result = Some(message_id);
            row.last_error = None;
            row.completed_at = Some(now);
            row.locked_until = None;
        }
        Delivery::Retry(delay, error) => services::retry_row(&mut row, now, delay, error),
        Delivery::Fail(error) => services::fail_row(&mut row, now, error),
    }
    state
        .depot
        .service_outbox_save(&row)
        .await
        .map(|_| ())
        .map_err(|error| error.to_string())
}

enum Delivery {
    Sent(String),
    Retry(i64, String),
    Fail(String),
}

async fn deliver(state: &ApiState, ses: &mttx_aws::Ses, row: &mut ServiceOutboxRow) -> Delivery {
    let payload = match services::decrypt_payload::<EmailPayload>(state, &row.id, &row.payload) {
        Ok(payload) => payload,
        Err(error) => return Delivery::Fail(error),
    };
    let Some(template) = Template::from_parts(&payload.template_id, &payload.params) else {
        return Delivery::Fail(format!(
            "invalid_template_params: the params do not match the {} template",
            payload.template_id
        ));
    };
    let Ok(to) = Email::parse(&payload.to) else {
        return Delivery::Fail("invalid_request: to must be one email address".to_owned());
    };
    let tenant = match state.depot.tenant_get(&row.tenant_id).await {
        Ok(Some(tenant)) => tenant,
        Ok(None) => return Delivery::Fail("the tenant no longer exists".to_owned()),
        Err(error) => return Delivery::Retry(60, error.to_string()),
    };
    row.attempts = row.attempts.saturating_add(1);
    match send_ses(state, ses, &tenant, &to, &template).await {
        Ok(message_id) => Delivery::Sent(message_id),
        Err(error) if is_daily_limit(&error) => {
            let now = state.now().unix_timestamp();
            Delivery::Retry(86_400 - now.rem_euclid(86_400), error.to_string())
        }
        Err(error) if error.is_retryable() => Delivery::Retry(
            services::retry_delay_seconds(row.attempts),
            error.to_string(),
        ),
        Err(error) => Delivery::Fail(error.to_string()),
    }
}

/// The Worker's `isDailyLimit`: SES's daily sending quota is shared by every
/// tenant, so mail waits for it to reset at midnight UTC.
fn is_daily_limit(error: &mttx_aws::SesError) -> bool {
    let mttx_aws::SesError::Response { code, message, .. } = error else {
        return false;
    };
    let text = format!("{code} {message}").to_ascii_lowercase();
    text.contains("limitexceeded")
        || text.contains("quota exceeded")
        || (text.contains("daily") && text.contains("quota"))
}

async fn send_ses(
    state: &ApiState,
    ses: &mttx_aws::Ses,
    tenant: &Tenant,
    to: &Email,
    template: &Template,
) -> Result<String, mttx_aws::SesError> {
    let rendered = template.render(&tenant.name, state.base_url());
    ses.send(&mttx_aws::OutboundEmail {
        from: CLOUD_SENDER,
        to: to.as_str(),
        subject: &rendered.subject,
        text: &rendered.text,
        html: Some(&rendered.html),
    })
    .await
}
