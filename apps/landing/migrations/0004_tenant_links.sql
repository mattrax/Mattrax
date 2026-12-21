-- Hosted services: tenant links, the persistent connection between a tenant
-- and Mattrax Services. Self-hosted links are created pending, approved by a
-- Services account and activated once Stripe Checkout completes. Hosted
-- (Cloud) links are created active by the Cloud platform.

CREATE TABLE tenant_links (
    -- tl_...
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('self_hosted', 'hosted')),
    -- Self-hosted links only; set on approval.
    account_id TEXT REFERENCES accounts(id),
    -- Hosted links only; self-hosted links bill through their account.
    stripe_customer_id TEXT UNIQUE,
    local_tenant_id TEXT NOT NULL,
    -- 1-64 printable characters.
    tenant_name TEXT NOT NULL,
    server_origin TEXT NOT NULL,
    -- Updated from a header on every signed call.
    server_version TEXT,
    -- Raw ML-DSA-65, 1952 bytes.
    public_key BLOB NOT NULL UNIQUE,
    -- Only used to answer link_key_replaced.
    previous_public_key BLOB,
    status TEXT NOT NULL CHECK (status IN ('pending', 'active', 'revoked')),
    -- While pending.
    user_code_hash TEXT,
    user_code_attempts INTEGER NOT NULL DEFAULT 0,
    -- While pending.
    expires_at INTEGER,
    -- One-time re-key code from the owner.
    rekey_code_hash TEXT,
    rekey_code_expires_at INTEGER,
    -- Open Checkout session, reused until it completes or expires.
    checkout_session_id TEXT,
    stripe_subscription_id TEXT UNIQUE,
    stripe_status TEXT,
    -- Last fetch before a billing refusal.
    stripe_checked_at INTEGER,
    -- For the pending-link caps.
    created_ip_prefix TEXT NOT NULL,
    -- Activation, re-key and revocation times are in audit_events.
    created_at INTEGER NOT NULL
);

CREATE INDEX tenant_links_account ON tenant_links (account_id);
-- The pending-link caps count by network and in total over the last day.
CREATE INDEX tenant_links_created ON tenant_links (created_ip_prefix, created_at);
CREATE INDEX tenant_links_created_at ON tenant_links (created_at);