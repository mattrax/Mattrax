-- Personal tokens are removed; api_tokens holds only OAuth access tokens (MySQL).
DELETE FROM api_tokens WHERE kind <> 'access' OR session_id IS NULL;
ALTER TABLE api_tokens
  DROP CHECK chk_api_tokens_kind,
  DROP CHECK chk_api_tokens_session,
  DROP COLUMN kind,
  DROP COLUMN name,
  MODIFY COLUMN session_id VARCHAR(64) NOT NULL;
