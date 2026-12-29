//! The audit log: events recorded in the transaction of the change they describe, read
//! back through compiled filters, and removed once they pass their tenant's retention.

use mttx_authz::{AuditSource, Grant, Granted, Purge, Server, System, TenantScoped, audit_event};
use mttx_domain::audit::{AuditData, AuditEvent, AuditFilter, Outcome, SessionHint};
use mttx_domain::{AuditEventId, Identifier, ParseError};

use super::audit_sql::{self, INSERT_COLUMNS};
use super::*;

/// The most events one read returns.
const MAX_PAGE: u32 = 500;
/// The most rows one purge statement deletes.
const PURGE_CHUNK: u32 = 200;

/// One page of the audit log, newest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditPage {
    /// The events on this page, newest first.
    pub items: Vec<AuditEvent>,
    /// Where the next page starts, or `None` on the last page.
    pub next: Option<AuditCursor>,
}

/// A position in the audit log: the last event of a page. Clients receive it as opaque text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuditCursor {
    /// When the event happened.
    pub at: Timestamp,
    /// The event.
    pub id: AuditEventId,
}

impl AuditCursor {
    fn of(event: &AuditEvent) -> Self {
        Self {
            at: event.at,
            id: event.id.clone(),
        }
    }

    /// The cursor as opaque text: hex of its timestamp and identifier.
    pub fn encode(&self) -> String {
        hex_encode(format!("{}|{}", self.at.to_sql_text(), self.id).as_bytes())
    }

    /// Reads a cursor that `encode` wrote. Any other text is an error.
    pub fn decode(text: &str) -> Result<Self, ParseError> {
        let invalid = || ParseError::new("invalid audit cursor");
        let bytes = hex_decode(text).ok_or_else(invalid)?;
        let decoded = String::from_utf8(bytes).map_err(|_| invalid())?;
        let (at, id) = decoded.split_once('|').ok_or_else(invalid)?;
        Ok(Self {
            at: Timestamp::parse(at)?,
            id: AuditEventId::parse(id)?,
        })
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn hex_decode(text: &str) -> Option<Vec<u8>> {
    if !text.is_ascii() || text.len() % 2 != 0 {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).ok())
        .collect()
}

/// Records an event inside the caller's transaction, so it commits or rolls back with the change it describes.
pub(crate) async fn insert_audit(tx: &mut Transaction, event: &AuditEvent) -> Result<(), Error> {
    let values = audit_sql::insert_values(event)?;
    let mut query = mttx_sql::query(format!(
        "INSERT INTO audit_events ({INSERT_COLUMNS}) VALUES ({})",
        placeholders(values.len())
    ));
    for value in values {
        query = query.bind(value);
    }
    query.execute(&mut *tx).await?;
    Ok(())
}

fn clamp_page(limit: u32) -> u32 {
    limit.clamp(1, MAX_PAGE)
}

/// A table whose rows expire: the key that identifies a row, and the time it is compared against retention.
#[derive(Clone, Copy)]
struct Expiring {
    table: &'static str,
    key: &'static str,
    time: &'static str,
}

const EXPIRING: [Expiring; 2] = [
    Expiring {
        table: "audit_events",
        key: "id",
        time: "at",
    },
    Expiring {
        table: "audit_session_markers",
        key: "session_hint",
        time: "created_at",
    },
];

impl Depot {
    /// The event for a change `grant` covers, stamped with the depot's clock and a new
    /// identifier. The grant's principal is the actor and its tenant the event's tenant.
    pub(crate) fn audit<G>(&self, grant: &G, outcome: Outcome, data: AuditData) -> AuditEvent
    where
        G: Granted,
        G::Principal: AuditSource,
        G::Scope: TenantScoped,
    {
        let id = AuditEventId::generate(&*self.clock, &*self.entropy);
        audit_event(grant, id, self.clock.now(), outcome, data)
    }

    /// Records the event for a change inside the caller's transaction, so the event commits or
    /// rolls back with the change it describes.
    pub(crate) async fn record<G>(
        &self,
        tx: &mut Transaction,
        grant: &G,
        outcome: Outcome,
        data: AuditData,
    ) -> Result<(), Error>
    where
        G: Granted,
        G::Principal: AuditSource,
        G::Scope: TenantScoped,
    {
        let event = self.audit(grant, outcome, data);
        insert_audit(tx, &event).await
    }

    /// Records the event for a change `grant` covers in `tenant`, for a grant whose scope
    /// spans tenants. The event names the grant's principal and origin, and the tenant the
    /// change touched.
    pub(crate) async fn record_in<G>(
        &self,
        tx: &mut Transaction,
        tenant: &TenantId,
        grant: &G,
        outcome: Outcome,
        data: AuditData,
    ) -> Result<(), Error>
    where
        G: Granted,
        G::Principal: AuditSource,
    {
        let event = AuditEvent::new(
            AuditEventId::generate(&*self.clock, &*self.entropy),
            tenant.clone(),
            self.clock.now(),
            grant.actor(),
            grant.origin().cloned(),
            outcome,
            data,
        );
        insert_audit(tx, &event).await
    }

    /// Appends an event that no other write records, such as a read or a check-in that changes nothing.
    pub async fn audit_append(&self, event: &AuditEvent) -> Result<(), Error> {
        op("append audit event", async {
            let mut tx = begin_tx(&self.pool).await?;
            insert_audit(&mut tx, event).await?;
            tx.commit().await?;
            Ok(())
        })
        .await
    }

    /// One page of a tenant's events that match `filter`, newest first. Pass the previous
    /// page's `next` as `cursor`. `limit` is clamped to 1 to 500.
    pub async fn audit_list(
        &self,
        tenant: &TenantId,
        filter: &AuditFilter,
        cursor: Option<AuditCursor>,
        limit: u32,
    ) -> Result<AuditPage, Error> {
        op("list audit events", async {
            let limit = clamp_page(limit);
            let (condition, params) = audit_sql::compile(filter);
            let mut query = mttx_sql::query(format!(
                "SELECT data FROM audit_events WHERE tenant_id = ? AND {condition}"
            ))
            .bind(tenant);
            for value in params {
                query = query.bind(value);
            }
            if let Some(cursor) = &cursor {
                query = query
                    .push(" AND (at < ? OR (at = ? AND id < ?))")
                    .bind(cursor.at)
                    .bind(cursor.at)
                    .bind(cursor.id.to_string());
            }
            let rows: Vec<(Json<AuditEvent>,)> = query
                .push(" ORDER BY at DESC, id DESC LIMIT ?")
                .bind(i64::from(limit) + 1)
                .fetch_all(&self.pool)
                .await?;
            let more = rows.len() > limit as usize;
            let items: Vec<AuditEvent> = rows
                .into_iter()
                .take(limit as usize)
                .map(|(Json(event),)| event)
                .collect();
            let next = if more {
                items.last().map(AuditCursor::of)
            } else {
                None
            };
            Ok(AuditPage { items, next })
        })
        .await
    }

    /// One of a tenant's events, or `None` when the tenant has no event with that identifier.
    pub async fn audit_get(
        &self,
        tenant: &TenantId,
        id: &AuditEventId,
    ) -> Result<Option<AuditEvent>, Error> {
        op("get audit event", async {
            let row: Option<(Json<AuditEvent>,)> =
                mttx_sql::query("SELECT data FROM audit_events WHERE tenant_id = ? AND id = ?")
                    .bind(tenant)
                    .bind(id.to_string())
                    .fetch_optional(&self.pool)
                    .await?;
            Ok(row.map(|(Json(event),)| event))
        })
        .await
    }

    /// The events that match `filter`, happened at or after `from`, and sort after `after` in
    /// `(at, id)` order, oldest first. A stream reads a burst through by passing the last event of each
    /// page back as `after`. `limit` is clamped to 1 to 500.
    pub async fn audit_since(
        &self,
        tenant: &TenantId,
        filter: &AuditFilter,
        from: Timestamp,
        after: Option<&AuditCursor>,
        limit: u32,
    ) -> Result<Vec<AuditEvent>, Error> {
        op("read audit events since", async {
            let limit = clamp_page(limit);
            let (condition, params) = audit_sql::compile(filter);
            let mut query = mttx_sql::query(format!(
                "SELECT data FROM audit_events WHERE tenant_id = ? AND at >= ? AND {condition}"
            ))
            .bind(tenant)
            .bind(from);
            for value in params {
                query = query.bind(value);
            }
            if let Some(cursor) = after {
                query = query
                    .push(" AND (at > ? OR (at = ? AND id > ?))")
                    .bind(cursor.at)
                    .bind(cursor.at)
                    .bind(cursor.id.to_string());
            }
            let rows: Vec<(Json<AuditEvent>,)> = query
                .push(" ORDER BY at ASC, id ASC LIMIT ?")
                .bind(i64::from(limit))
                .fetch_all(&self.pool)
                .await?;
            Ok(rows.into_iter().map(|(Json(event),)| event).collect())
        })
        .await
    }

    /// Marks a session as seen in the event's tenant, and records `event` in the same
    /// transaction. Returns `true` only for the first call for that session and tenant, which
    /// is the only call that records the event.
    pub async fn audit_session_first_use(
        &self,
        hint: &SessionHint,
        event: &AuditEvent,
    ) -> Result<bool, Error> {
        op("record audit session", async {
            let mut tx = begin_tx(&self.pool).await?;
            let sql = format!(
                "INSERT INTO audit_session_markers (tenant_id, session_hint, created_at) VALUES (?, ?, ?){}",
                self.pool
                    .dialect()
                    .insert_ignore("tenant_id, session_hint", "session_hint")
            );
            let inserted = mttx_sql::query(sql)
                .bind(&event.tenant)
                .bind(hint.as_str())
                .bind(event.at)
                .execute(&mut tx)
                .await?;
            let first = inserted.rows_affected() == 1;
            if first {
                insert_audit(&mut tx, event).await?;
            }
            tx.commit().await?;
            Ok(first)
        })
        .await
    }

    /// Deletes events and session markers older than their tenant's `audit_retention_days`
    /// at `now`, at most `batch` rows in all, oldest tenants first. Returns the rows deleted.
    /// Purging records no event.
    pub async fn audit_purge_expired(
        &self,
        _grant: &Grant<Purge, Server, System>,
        now: Timestamp,
        batch: u32,
    ) -> Result<u64, Error> {
        op("purge audit log", async {
            let tenants: Vec<(TenantId, i64)> =
                mttx_sql::query("SELECT id, audit_retention_days FROM tenants")
                    .fetch_all(&self.pool)
                    .await?;
            let mut budget = u64::from(batch);
            let mut purged = 0;
            for (tenant, days) in tenants {
                let cutoff = now.add_days(-days);
                for expiring in EXPIRING {
                    purged += self
                        .purge_expired_rows(&tenant, cutoff, expiring, &mut budget)
                        .await?;
                }
                if budget == 0 {
                    break;
                }
            }
            Ok(purged)
        })
        .await
    }

    async fn purge_expired_rows(
        &self,
        tenant: &TenantId,
        cutoff: Timestamp,
        expiring: Expiring,
        budget: &mut u64,
    ) -> Result<u64, Error> {
        let Expiring { table, key, time } = expiring;
        let mut purged = 0;
        while *budget > 0 {
            let chunk = PURGE_CHUNK.min(u32::try_from(*budget).unwrap_or(u32::MAX));
            let keys: Vec<(String,)> = mttx_sql::query(format!(
                "SELECT {key} FROM {table} WHERE tenant_id = ? AND {time} < ? ORDER BY {time}, {key} LIMIT ?"
            ))
            .bind(tenant)
            .bind(cutoff)
            .bind(i64::from(chunk))
            .fetch_all(&self.pool)
            .await?;
            if keys.is_empty() {
                break;
            }
            let mut delete = mttx_sql::query(format!(
                "DELETE FROM {table} WHERE tenant_id = ? AND {key} IN ({})",
                placeholders(keys.len())
            ))
            .bind(tenant);
            for (value,) in &keys {
                delete = delete.bind(value);
            }
            let removed = delete.execute(&self.pool).await?.rows_affected();
            purged += removed;
            *budget = budget.saturating_sub(removed);
            if removed == 0 || keys.len() < chunk as usize {
                break;
            }
        }
        Ok(purged)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tear_pbt::test]
    fn a_cursor_decodes_to_itself(seconds: i32, label: String) {
        let cursor = AuditCursor {
            at: Timestamp::from_unix_timestamp(i64::from(seconds)).expect("within range"),
            id: AuditEventId::from_label(&label),
        };
        assert_eq!(AuditCursor::decode(&cursor.encode()), Ok(cursor));
    }

    #[tear_pbt::test]
    fn decoding_any_text_never_panics(text: String) {
        let _ = AuditCursor::decode(&text);
    }
}
