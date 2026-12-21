-- Hosted services: Services accounts (email-code login and browser sessions)
-- and the audit log. Step 4 uses the audit log's reservation columns for
-- tenant email and APNs signing.

CREATE TABLE accounts (
    id TEXT PRIMARY KEY,
    -- Lowercase and verified.
    email TEXT NOT NULL UNIQUE,
    stripe_customer_id TEXT UNIQUE,
    created_at INTEGER NOT NULL
);

CREATE TABLE account_sessions (
    token_hash TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id),
    created_at INTEGER NOT NULL,
    -- 30 days; logout deletes the row.
    expires_at INTEGER NOT NULL
);

CREATE TABLE account_login_codes (
    id TEXT PRIMARY KEY,
    email TEXT NOT NULL,
    -- The /24 or /64 of the requester.
    ip_prefix TEXT NOT NULL,
    code_hash TEXT NOT NULL,
    -- The code is dead after 5 wrong attempts.
    attempts INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    consumed_at INTEGER
);

CREATE INDEX account_login_codes_email ON account_login_codes (email, created_at);
CREATE INDEX account_login_codes_ip ON account_login_codes (ip_prefix, created_at);
CREATE INDEX account_login_codes_created ON account_login_codes (created_at);
-- Wrong attempts per email per day are summed from attempts on that email's codes.

CREATE TABLE audit_events (
    id TEXT PRIMARY KEY,
    occurred_at INTEGER NOT NULL,
    account_id TEXT,
    tenant_link_id TEXT,
    -- account:<id> | server:<link> | platform | stripe | system
    actor TEXT NOT NULL,
    -- For example link_activated, link_rekeyed, email_sent, login_code_sent, apns_signed.
    event TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'done' CHECK (state IN ('pending', 'done')),
    -- While pending; used to take over stale reservations.
    reserved_at INTEGER,
    -- Server outbox row ID, for idempotency.
    request_id TEXT,
    body_sha256 TEXT,
    -- For example the email message ID or plist hash.
    outcome TEXT,
    -- Email events only.
    recipient TEXT,
    -- Redacted, never codes or tokens.
    metadata TEXT NOT NULL DEFAULT '{}'
);

CREATE INDEX audit_events_tenant ON audit_events (tenant_link_id, event, occurred_at);
CREATE INDEX audit_events_recipient ON audit_events (recipient, occurred_at) WHERE recipient IS NOT NULL;
CREATE UNIQUE INDEX audit_events_request ON audit_events (tenant_link_id, request_id) WHERE request_id IS NOT NULL;
-- The daily cron's email quota check and retention deletes scan by time.
CREATE INDEX audit_events_occurred ON audit_events (occurred_at);