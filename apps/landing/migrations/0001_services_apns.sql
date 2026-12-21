-- Hosted services: APNs CSR signing links (/services/api/v1/apns).

CREATE TABLE IF NOT EXISTS services_apns_links (
    id TEXT PRIMARY KEY,
    -- Base64-encoded DER CSR.
    csr_der TEXT NOT NULL,
    csr_sha256 TEXT NOT NULL,
    tenant_name TEXT NOT NULL,
    server_origin TEXT NOT NULL,
    poll_token_hash TEXT NOT NULL,
    state TEXT NOT NULL,
    -- Base64-encoded signed plist, present once state is signed.
    plist TEXT,
    verified_email TEXT,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    signed_at INTEGER
);

CREATE INDEX IF NOT EXISTS services_apns_links_state_expires
    ON services_apns_links (state, expires_at);

CREATE TABLE IF NOT EXISTS services_apns_codes (
    id TEXT PRIMARY KEY,
    link_id TEXT NOT NULL,
    email TEXT NOT NULL,
    code_hash TEXT NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    consumed_at INTEGER
);

CREATE INDEX IF NOT EXISTS services_apns_codes_lookup
    ON services_apns_codes (link_id, email, created_at DESC);

CREATE TABLE IF NOT EXISTS services_apns_sessions (
    token_hash TEXT PRIMARY KEY,
    link_id TEXT NOT NULL,
    email TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS services_apns_sessions_expires
    ON services_apns_sessions (expires_at);

CREATE TABLE IF NOT EXISTS services_apns_rate_limits (
    key TEXT NOT NULL,
    window_start INTEGER NOT NULL,
    count INTEGER NOT NULL,
    PRIMARY KEY (key, window_start)
);

CREATE INDEX IF NOT EXISTS services_apns_rate_limits_window
    ON services_apns_rate_limits (window_start);
