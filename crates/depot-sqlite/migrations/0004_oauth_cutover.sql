-- Personal tokens are removed; api_tokens holds only OAuth access tokens (SQLite).
DELETE FROM api_tokens WHERE kind <> 'access' OR session_id IS NULL;

CREATE TABLE api_tokens_new (
  id            TEXT PRIMARY KEY,
  email         TEXT NOT NULL,
  session_id    TEXT NOT NULL REFERENCES sessions(id),
  secret_sha256 BLOB NOT NULL,
  created_at    TEXT NOT NULL,
  expires_at    TEXT NOT NULL,
  last_used_at  TEXT NULL
);
INSERT INTO api_tokens_new
  (id, email, session_id, secret_sha256, created_at, expires_at, last_used_at)
SELECT id, email, session_id, secret_sha256, created_at, expires_at, last_used_at
FROM api_tokens WHERE kind = 'access' AND session_id IS NOT NULL;
DROP TABLE api_tokens;
ALTER TABLE api_tokens_new RENAME TO api_tokens;
CREATE INDEX idx_api_tokens_email ON api_tokens(email);
CREATE INDEX idx_api_tokens_session_id ON api_tokens(session_id);
