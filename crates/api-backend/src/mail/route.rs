//! Where tenant email goes. Callers pick a template and a recipient; this
//! module picks the transport:
//!
//! - an SMTP or log mailer from `MATTRAX_SMTP_URL`, for self-hosted servers;
//! - Amazon SES directly, in Mattrax Cloud, with the EC2 instance role;
//! - otherwise Mattrax Services, which sends for linked tenants.
//!
//! Mattrax Cloud sends the same templates, from the same sender and within the
//! same caps as the Services Worker sends for hosted tenants. It only skips
//! the hop from EC2 through Cloudflare back to SES.

use std::sync::Arc;
use std::time::Duration;

use mttx_depot::{ServiceOutboxRow, ServiceOutboxState, TenantServiceLink};
use mttx_domain::{Email, Tenant, TenantId, Timestamp};

use super::Mailer;
use super::templates::Template;
use crate::services::{self, EmailPayload};
use crate::state::ApiState;

/// Who Mattrax Cloud email is from, as the Worker's `MATTRAX_SENDER`.
pub(crate) const CLOUD_SENDER: &str = "Mattrax <hello@mattrax.app>";

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// The Worker's rolling-day caps (`TENANT_CAPS` in `apps/landing/src/services/tenant.ts`).
const LOGIN_CODES: usize = 200;
const LOGIN_CODES_PER_RECIPIENT: usize = 10;
const EMAILS: usize = 500;
const EMAILS_TRIALING: usize = 50;
const EMAILS_PER_RECIPIENT: usize = 20;
const EMAILS_PER_RECIPIENT_ALL_TENANTS: usize = 50;

/// How a sign-in code reaches someone.
pub(crate) enum LoginCodeRoute {
    Mailer(Arc<dyn Mailer>),
    Ses(mttx_aws::Ses, Tenant),
    Services(TenantId, TenantServiceLink),
}

/// Whether this server can send sign-in codes at all.
pub(crate) async fn login_available(state: &ApiState) -> bool {
    state.mailer.is_some()
        || state.ses.is_some()
        || services::has_active_link(state).await.unwrap_or(false)
}

/// How to send `email` a sign-in code, or `None` when it can't be sent.
pub(crate) async fn login_code_route(
    state: &ApiState,
    email: &Email,
) -> Result<Option<LoginCodeRoute>, String> {
    if let Some(mailer) = &state.mailer {
        return Ok(Some(LoginCodeRoute::Mailer(Arc::clone(mailer))));
    }
    if let Some(ses) = &state.ses {
        let tenants = state
            .depot
            .tenant_list_for(email, false)
            .await
            .map_err(|error| error.to_string())?;
        return Ok(tenants
            .into_iter()
            .next()
            .map(|tenant| LoginCodeRoute::Ses(ses.clone(), tenant)));
    }
    Ok(services::active_link_for_account(state, email)
        .await?
        .map(|(tenant, link)| LoginCodeRoute::Services(tenant, link)))
}

pub(crate) async fn send_login_code(
    state: &ApiState,
    route: LoginCodeRoute,
    to: &Email,
    code: &str,
) -> Result<(), String> {
    match route {
        LoginCodeRoute::Mailer(mailer) => mailer
            .send_code(to, code)
            .await
            .map_err(|error| error.to_string()),
        LoginCodeRoute::Ses(ses, tenant) => {
            let template = Template::LoginCode {
                code: code.to_owned(),
            };
            check_caps(state, &tenant.id, to, &template, false)
                .map_err(|_| "too many emails for this tenant or recipient".to_owned())?;
            send_ses(state, &ses, &tenant, to, &template)
                .await
                .map(|_| ())
                .map_err(|error| error.to_string())
        }
        LoginCodeRoute::Services(tenant, link) => {
            services::send_login_code_via_services(state, &tenant, &link, to, code).await
        }
    }
}

/// Queue an email to a tenant's account. The service outbox retries it until
/// it is sent or expires.
pub(crate) async fn queue(
    state: &ApiState,
    tenant: &TenantId,
    to: &Email,
    template: &Template,
    now: Timestamp,
) -> Result<(), String> {
    services::enqueue_email(state, tenant, to, template.id(), template.params(), now)
        .await
        .map(|_| ())
}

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
    let trialing = match state.depot.tenant_service_link_get(&row.tenant_id).await {
        Ok(link) => link.and_then(|link| link.billing_status).as_deref() == Some("trialing"),
        Err(error) => return Delivery::Retry(60, error.to_string()),
    };
    row.attempts = row.attempts.saturating_add(1);
    if let Err(retry_after) = check_caps(state, &tenant.id, &to, &template, trialing) {
        return Delivery::Retry(
            i64::try_from(retry_after).unwrap_or(3600),
            "rate_limited: too many emails for this tenant or recipient".to_owned(),
        );
    }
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

/// Count one email against the Worker's caps, or the seconds until it fits.
fn check_caps(
    state: &ApiState,
    tenant: &TenantId,
    to: &Email,
    template: &Template,
    trialing: bool,
) -> Result<(), u64> {
    let to = to.as_str();
    if matches!(template, Template::LoginCode { .. }) {
        state
            .limits
            .check(&format!("mail:login:{tenant}"), LOGIN_CODES, DAY)?;
        return state.limits.check(
            &format!("mail:login:{tenant}:{to}"),
            LOGIN_CODES_PER_RECIPIENT,
            DAY,
        );
    }
    let per_tenant = if trialing { EMAILS_TRIALING } else { EMAILS };
    state
        .limits
        .check(&format!("mail:email:{tenant}"), per_tenant, DAY)?;
    state.limits.check(
        &format!("mail:email:{tenant}:{to}"),
        EMAILS_PER_RECIPIENT,
        DAY,
    )?;
    state.limits.check(
        &format!("mail:email:*:{to}"),
        EMAILS_PER_RECIPIENT_ALL_TENANTS,
        DAY,
    )
}

async fn send_ses(
    state: &ApiState,
    ses: &mttx_aws::Ses,
    tenant: &Tenant,
    to: &Email,
    template: &Template,
) -> Result<String, mttx_aws::SesError> {
    let origin = state.public_url.as_deref().unwrap_or_default();
    let rendered = template.render(&tenant.name, origin);
    ses.send(&mttx_aws::OutboundEmail {
        from: CLOUD_SENDER,
        to: to.as_str(),
        subject: &rendered.subject,
        text: &rendered.text,
        html: Some(&rendered.html),
    })
    .await
}
