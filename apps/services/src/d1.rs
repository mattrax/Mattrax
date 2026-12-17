//! D1 implementation of the APNs link store.

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use services_backend::{
    ApnsLinkStore, LinkRecord, LinkState, MAX_CODE_ATTEMPTS, NewCode, NewLink, NewSession,
    SessionRecord, StoreError, StoreResult, VerifyOutcome, constant_time_eq,
};
use worker::D1Database;
use worker::wasm_bindgen::JsValue;

pub struct D1Store {
    db: D1Database,
}

impl D1Store {
    pub fn new(db: D1Database) -> Self {
        Self { db }
    }

    fn stmt(&self, sql: &str, args: &[JsValue]) -> StoreResult<worker::D1PreparedStatement> {
        let statement = self.db.prepare(sql);
        if args.is_empty() {
            Ok(statement)
        } else {
            statement.bind(args).map_err(d1_error)
        }
    }
}

fn d1_error(error: impl std::fmt::Display) -> StoreError {
    StoreError::new(format!("d1 error: {error}"))
}

fn text(value: &str) -> JsValue {
    JsValue::from_str(value)
}

fn integer(value: i64) -> JsValue {
    JsValue::from_f64(value as f64)
}

fn nullable_text(value: Option<&str>) -> JsValue {
    match value {
        Some(value) => JsValue::from_str(value),
        None => JsValue::null(),
    }
}

fn changed_rows(result: &worker::D1Result) -> usize {
    result
        .meta()
        .ok()
        .flatten()
        .and_then(|meta| meta.changes)
        .unwrap_or(0)
}

fn decode_blob(value: &str, field: &str) -> StoreResult<Vec<u8>> {
    STANDARD
        .decode(value)
        .map_err(|_| StoreError::new(format!("stored {field} is not valid base64")))
}

#[derive(Deserialize)]
struct LinkRow {
    id: String,
    csr_der: String,
    csr_sha256: String,
    tenant_name: String,
    server_origin: String,
    poll_token_hash: String,
    state: String,
    plist: Option<String>,
    verified_email: Option<String>,
    created_at: i64,
    expires_at: i64,
    signed_at: Option<i64>,
}

impl LinkRow {
    fn into_record(self) -> StoreResult<LinkRecord> {
        let csr_der = decode_blob(&self.csr_der, "CSR")?;
        let plist = match self.plist {
            Some(ref value) => Some(decode_blob(value, "plist")?),
            None => None,
        };
        Ok(LinkRecord {
            id: self.id,
            csr_der,
            csr_sha256: self.csr_sha256,
            tenant_name: self.tenant_name,
            server_origin: self.server_origin,
            poll_token_hash: self.poll_token_hash,
            state: LinkState::parse(&self.state)
                .ok_or_else(|| StoreError::new(format!("invalid link state '{}'", self.state)))?,
            plist,
            verified_email: self.verified_email,
            created_at: self.created_at,
            expires_at: self.expires_at,
            signed_at: self.signed_at,
        })
    }
}

const LINK_COLUMNS: &str = "id, csr_der, csr_sha256, tenant_name, server_origin, poll_token_hash, state, plist, verified_email, created_at, expires_at, signed_at";

#[derive(Deserialize)]
struct CodeRow {
    id: String,
    #[allow(dead_code)]
    link_id: String,
    #[allow(dead_code)]
    email: String,
    code_hash: String,
    attempts: i64,
    expires_at: i64,
    consumed_at: Option<i64>,
}

#[derive(Deserialize)]
struct SessionRow {
    token_hash: String,
    link_id: String,
    email: String,
    created_at: i64,
    expires_at: i64,
}

impl From<SessionRow> for SessionRecord {
    fn from(row: SessionRow) -> Self {
        Self {
            token_hash: row.token_hash,
            link_id: row.link_id,
            email: row.email,
            created_at: row.created_at,
            expires_at: row.expires_at,
        }
    }
}

#[derive(Deserialize)]
struct CountRow {
    count: i64,
}

#[async_trait(?Send)]
impl ApnsLinkStore for D1Store {
    async fn link_create(&self, link: NewLink) -> StoreResult<()> {
        let statement = self.stmt(
            "INSERT INTO services_apns_links (id, csr_der, csr_sha256, tenant_name, server_origin, poll_token_hash, state, created_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            &[
                text(&link.id),
                text(&STANDARD.encode(&link.csr_der)),
                text(&link.csr_sha256),
                text(&link.tenant_name),
                text(&link.server_origin),
                text(&link.poll_token_hash),
                text(link.state.as_str()),
                integer(link.created_at),
                integer(link.expires_at),
            ],
        )?;
        statement.run().await.map_err(d1_error)?;
        Ok(())
    }

    async fn link_get(&self, id: &str) -> StoreResult<Option<LinkRecord>> {
        let sql = format!("SELECT {LINK_COLUMNS} FROM services_apns_links WHERE id = ?1 LIMIT 1");
        let row = self
            .stmt(&sql, &[text(id)])?
            .first::<LinkRow>(None)
            .await
            .map_err(d1_error)?;
        match row {
            Some(row) => Ok(Some(row.into_record()?)),
            None => Ok(None),
        }
    }

    async fn link_set_state(
        &self,
        id: &str,
        state: LinkState,
        plist: Option<&[u8]>,
        now: i64,
    ) -> StoreResult<()> {
        let plist = plist.map(|bytes| STANDARD.encode(bytes));
        let statement = self.stmt(
            "UPDATE services_apns_links SET state = ?1, plist = COALESCE(?2, plist), signed_at = CASE WHEN ?1 = 'signed' THEN COALESCE(signed_at, ?3) ELSE signed_at END WHERE id = ?4",
            &[
                text(state.as_str()),
                nullable_text(plist.as_deref()),
                integer(now),
                text(id),
            ],
        )?;
        statement.run().await.map_err(d1_error)?;
        Ok(())
    }

    async fn link_set_verified_email(&self, id: &str, email: &str) -> StoreResult<()> {
        let statement = self.stmt(
            "UPDATE services_apns_links SET verified_email = ?1 WHERE id = ?2",
            &[text(email), text(id)],
        )?;
        statement.run().await.map_err(d1_error)?;
        Ok(())
    }

    async fn code_create(&self, code: NewCode) -> StoreResult<()> {
        let statement = self.stmt(
            "INSERT INTO services_apns_codes (id, link_id, email, code_hash, created_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            &[
                text(&code.id),
                text(&code.link_id),
                text(&code.email),
                text(&code.code_hash),
                integer(code.created_at),
                integer(code.expires_at),
            ],
        )?;
        statement.run().await.map_err(d1_error)?;
        Ok(())
    }

    async fn code_invalidate(&self, link_id: &str, email: &str, now: i64) -> StoreResult<()> {
        let statement = self.stmt(
            "UPDATE services_apns_codes SET consumed_at = ?1 WHERE link_id = ?2 AND email = ?3 AND consumed_at IS NULL",
            &[integer(now), text(link_id), text(email)],
        )?;
        statement.run().await.map_err(d1_error)?;
        Ok(())
    }

    async fn code_verify(
        &self,
        link_id: &str,
        email: &str,
        code_hash: &str,
        now: i64,
    ) -> StoreResult<VerifyOutcome> {
        let row = self
            .stmt(
                "SELECT id, link_id, email, code_hash, attempts, expires_at, consumed_at FROM services_apns_codes WHERE link_id = ?1 AND email = ?2 AND consumed_at IS NULL ORDER BY created_at DESC, id DESC LIMIT 1",
                &[text(link_id), text(email)],
            )?
            .first::<CodeRow>(None)
            .await
            .map_err(d1_error)?;
        let Some(row) = row else {
            return Ok(VerifyOutcome::Gone);
        };
        if row.consumed_at.is_some()
            || now >= row.expires_at
            || row.attempts >= i64::from(MAX_CODE_ATTEMPTS)
        {
            return Ok(VerifyOutcome::Gone);
        }

        if constant_time_eq(row.code_hash.as_bytes(), code_hash.as_bytes()) {
            let result = self
                .stmt(
                    "UPDATE services_apns_codes SET consumed_at = ?1 WHERE id = ?2 AND consumed_at IS NULL AND code_hash = ?3",
                    &[integer(now), text(&row.id), text(code_hash)],
                )?
                .run()
                .await
                .map_err(d1_error)?;
            if changed_rows(&result) > 0 {
                Ok(VerifyOutcome::Ok)
            } else {
                Ok(VerifyOutcome::Gone)
            }
        } else {
            let result = self
                .stmt(
                    "UPDATE services_apns_codes SET attempts = attempts + 1 WHERE id = ?1 AND consumed_at IS NULL AND attempts < ?2",
                    &[text(&row.id), integer(i64::from(MAX_CODE_ATTEMPTS))],
                )?
                .run()
                .await
                .map_err(d1_error)?;
            if changed_rows(&result) == 0 {
                return Ok(VerifyOutcome::Gone);
            }
            let attempts = row.attempts.saturating_add(1).max(0) as u32;
            let attempts_left = MAX_CODE_ATTEMPTS.saturating_sub(attempts);
            Ok(VerifyOutcome::Wrong { attempts_left })
        }
    }

    async fn session_create(&self, session: NewSession) -> StoreResult<()> {
        let statement = self.stmt(
            "INSERT INTO services_apns_sessions (token_hash, link_id, email, created_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            &[
                text(&session.token_hash),
                text(&session.link_id),
                text(&session.email),
                integer(session.created_at),
                integer(session.expires_at),
            ],
        )?;
        statement.run().await.map_err(d1_error)?;
        Ok(())
    }

    async fn session_get(&self, token_hash: &str) -> StoreResult<Option<SessionRecord>> {
        let row = self
            .stmt(
                "SELECT token_hash, link_id, email, created_at, expires_at FROM services_apns_sessions WHERE token_hash = ?1 LIMIT 1",
                &[text(token_hash)],
            )?
            .first::<SessionRow>(None)
            .await
            .map_err(d1_error)?;
        Ok(row.map(SessionRecord::from))
    }

    async fn rate_limit_hit(
        &self,
        key: &str,
        limit: u32,
        window_seconds: i64,
        now: i64,
    ) -> StoreResult<bool> {
        let window = if window_seconds <= 0 {
            1
        } else {
            window_seconds
        };
        let window_start = now - now.rem_euclid(window);
        self.stmt(
            "INSERT INTO services_apns_rate_limits (key, window_start, count) VALUES (?1, ?2, 1) ON CONFLICT(key, window_start) DO UPDATE SET count = services_apns_rate_limits.count + 1",
            &[text(key), integer(window_start)],
        )?
        .run()
        .await
        .map_err(d1_error)?;
        let row = self
            .stmt(
                "SELECT count FROM services_apns_rate_limits WHERE key = ?1 AND window_start = ?2 LIMIT 1",
                &[text(key), integer(window_start)],
            )?
            .first::<CountRow>(None)
            .await
            .map_err(d1_error)?;
        let count = row.map(|row| row.count).unwrap_or(1);
        Ok(count <= i64::from(limit))
    }
}
