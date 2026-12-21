-- Hosted services: Apple MDM vendor certificate renewal. Replaces the
-- anonymous APNs signing links from 0001, which are removed.

DROP TABLE IF EXISTS services_apns_links;
DROP TABLE IF EXISTS services_apns_codes;
DROP TABLE IF EXISTS services_apns_sessions;
DROP TABLE IF EXISTS services_apns_rate_limits;

CREATE TABLE vendor_certificates (
    id TEXT PRIMARY KEY,
    csr_der BLOB NOT NULL,
    -- NULL while waiting for Apple.
    certificate_der BLOB,
    not_after INTEGER,
    -- At most one row is live.
    live INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    activated_at INTEGER
);

CREATE UNIQUE INDEX vendor_certificates_live ON vendor_certificates (live) WHERE live = 1;

CREATE TABLE vendor_upload_tokens (
    token_hash TEXT PRIMARY KEY,
    -- 3 days after the email that carried it.
    expires_at INTEGER NOT NULL
);