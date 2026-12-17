//! Shared SQL implementations for the OAuth, session and passkey depot methods.
//!
//! SQLite and MySQL use the same placeholders and column types for these
//! tables, so the query bodies live here and each backend only declares thin
//! trait wrappers.

#[macro_export]
macro_rules! oauth_depot_sql {
    ($pool:ty, $row:ty) => {
        async fn token_session_id_sql(
            pool: &$pool,
            table: &str,
            id: &TokenId,
            secret_sha256: &[u8; 32],
        ) -> Result<Option<SessionId>, Error> {
            const OP: &str = "find session for token";
            let row: Option<(String, Vec<u8>)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "SELECT session_id, secret_sha256 FROM {table} WHERE id = ?"
            )))
            .bind(id.as_str())
            .fetch_optional(pool)
            .await
            .db(OP)?;
            let Some((session_id, stored)) = row else {
                return Ok(None);
            };
            if !constant_time_eq(&stored, secret_sha256) {
                return Ok(None);
            }
            SessionId::parse(&session_id).db(OP).map(Some)
        }

        async fn token_session_sql(
            pool: &$pool,
            table: &str,
            id: &TokenId,
            secret_sha256: &[u8; 32],
        ) -> Result<Option<SessionRecord>, Error> {
            use sqlx::Row as _;
            const OP: &str = "find session for token";
            let row = sqlx::query(sqlx::AssertSqlSafe(format!(
                "SELECT s.id, s.email, s.kind, s.principal, s.client_id, s.scopes, s.idp,
                        s.created_at, s.expires_at, s.revoked_at, t.secret_sha256
                 FROM {table} t JOIN sessions s ON s.id = t.session_id
                 WHERE t.id = ?"
            )))
            .bind(id.as_str())
            .fetch_optional(pool)
            .await
            .db(OP)?;
            let Some(row) = row else {
                return Ok(None);
            };
            let stored: &[u8] = row.try_get_unchecked(10).db(OP)?;
            if !constant_time_eq(stored, secret_sha256) {
                return Ok(None);
            }
            session_from_row(&row, OP).map(Some)
        }

        async fn oauth_request_by_str_sql(
            pool: &$pool,
            column: &str,
            value: &str,
        ) -> Result<Option<OAuthRequestRecord>, Error> {
            const OP: &str = "find oauth request";
            let row = sqlx::query(sqlx::AssertSqlSafe(format!(
                "SELECT {OAUTH_REQUEST_COLUMNS} FROM oauth_requests WHERE {column} = ?"
            )))
            .bind(value)
            .fetch_optional(pool)
            .await
            .db(OP)?;
            row.map(|row| oauth_request_from_row(&row, OP)).transpose()
        }

        async fn oauth_request_by_hash_sql(
            pool: &$pool,
            column: &str,
            hash: &[u8; 32],
        ) -> Result<Option<OAuthRequestRecord>, Error> {
            const OP: &str = "find oauth request";
            let row = sqlx::query(sqlx::AssertSqlSafe(format!(
                "SELECT {OAUTH_REQUEST_COLUMNS} FROM oauth_requests WHERE {column} = ?"
            )))
            .bind(hash.to_vec())
            .fetch_optional(pool)
            .await
            .db(OP)?;
            row.map(|row| oauth_request_from_row(&row, OP)).transpose()
        }

        const OAUTH_REQUEST_COLUMNS: &str = "id, client_id, client_source, client_snapshot, redirect_uri, scopes, pkce_challenge, state, session_id, approved_by, status, code_hash, code_expires_at, device_code_hash, user_code, poll_interval, last_polled_at, issued_session_id, expires_at, created_at, approved_at, consumed_at";

        fn oauth_request_from_row(
            row: &$row,
            op: &'static str,
        ) -> Result<OAuthRequestRecord, Error> {
            use sqlx::Row as _;
            let status = row.try_get_unchecked::<&str, _>(10).db(op)?;
            let source = row.try_get_unchecked::<&str, _>(2).db(op)?;
            let session_id = row
                .try_get_unchecked::<Option<&str>, _>(8)
                .db(op)?;
            let approved_by = row
                .try_get_unchecked::<Option<&str>, _>(9)
                .db(op)?;
            let expires_at = row.try_get_unchecked::<&str, _>(18).db(op)?;
            let code_expires_at = row
                .try_get_unchecked::<Option<&str>, _>(12)
                .db(op)?;
            let last_polled_at = row
                .try_get_unchecked::<Option<&str>, _>(16)
                .db(op)?;
            let issued_session_id = row
                .try_get_unchecked::<Option<&str>, _>(17)
                .db(op)?;
            Ok(OAuthRequestRecord {
                id: row.try_get_unchecked::<&str, _>(0).db(op)?.to_owned(),
                client_id: row.try_get_unchecked::<&str, _>(1).db(op)?.to_owned(),
                client_source: OAuthClientSource::parse(source)
                    .ok_or_else(|| data_error(op, format!("invalid client source '{source}'")))?,
                client_snapshot: row.try_get_unchecked::<&str, _>(3).db(op)?.to_owned(),
                redirect_uri: row
                    .try_get_unchecked::<Option<&str>, _>(4)
                    .db(op)?
                    .map(str::to_owned),
                scopes: row.try_get_unchecked::<&str, _>(5).db(op)?.to_owned(),
                pkce_challenge: row
                    .try_get_unchecked::<Option<&str>, _>(6)
                    .db(op)?
                    .map(str::to_owned),
                state: row
                    .try_get_unchecked::<Option<&str>, _>(7)
                    .db(op)?
                    .map(str::to_owned),
                session_id: session_id
                    .map(|id| SessionId::parse(id).db(op))
                    .transpose()?,
                approved_by: approved_by
                    .map(|email| decode_email(email, op))
                    .transpose()?,
                status: OAuthRequestStatus::parse(status)
                    .ok_or_else(|| data_error(op, format!("invalid oauth status '{status}'")))?,
                code_hash: row.try_get_unchecked(11).db(op)?,
                code_expires_at: code_expires_at.map(|ts| decode_ts(ts, op)).transpose()?,
                device_code_hash: row.try_get_unchecked(13).db(op)?,
                user_code: row
                    .try_get_unchecked::<Option<&str>, _>(14)
                    .db(op)?
                    .map(str::to_owned),
                poll_interval: row.try_get_unchecked(15).db(op)?,
                last_polled_at: last_polled_at.map(|ts| decode_ts(ts, op)).transpose()?,
                issued_session_id: issued_session_id
                    .map(|id| SessionId::parse(id).db(op))
                    .transpose()?,
                expires_at: decode_ts(expires_at, op)?,
            })
        }

        fn session_from_row(
            row: &$row,
            op: &'static str,
        ) -> Result<SessionRecord, Error> {
            use sqlx::Row as _;
            let kind = row.try_get_unchecked::<&str, _>(2).db(op)?;
            let principal = row.try_get_unchecked::<&str, _>(3).db(op)?;
            let created_at = row.try_get_unchecked::<&str, _>(7).db(op)?;
            let expires_at = row.try_get_unchecked::<&str, _>(8).db(op)?;
            let revoked_at = row
                .try_get_unchecked::<Option<&str>, _>(9)
                .db(op)?;
            Ok(SessionRecord {
                id: SessionId::parse(row.try_get_unchecked::<&str, _>(0).db(op)?).db(op)?,
                email: decode_email(row.try_get_unchecked::<&str, _>(1).db(op)?, op)?,
                kind: SessionKind::parse(kind)
                    .ok_or_else(|| data_error(op, format!("invalid session kind '{kind}'")))?,
                principal: SessionPrincipal::parse(principal)
                    .ok_or_else(|| data_error(op, format!("invalid principal '{principal}'")))?,
                client_id: row.try_get_unchecked::<&str, _>(4).db(op)?.to_owned(),
                scopes: row.try_get_unchecked::<&str, _>(5).db(op)?.to_owned(),
                idp: row
                    .try_get_unchecked::<Option<&str>, _>(6)
                    .db(op)?
                    .map(str::to_owned),
                created_at: decode_ts(created_at, op)?,
                expires_at: decode_ts(expires_at, op)?,
                revoked_at: revoked_at.map(|ts| decode_ts(ts, op)).transpose()?,
            })
        }

        fn passkey_from_row(
            row: &$row,
            op: &'static str,
        ) -> Result<PasskeyRecord, Error> {
            use sqlx::Row as _;
            let email = row.try_get_unchecked::<&str, _>(1).db(op)?;
            let sign_count: i64 = row.try_get_unchecked(3).db(op)?;
            Ok(PasskeyRecord {
                credential_id: row.try_get_unchecked::<&str, _>(0).db(op)?.to_owned(),
                email: decode_email(email, op)?,
                public_key: row.try_get_unchecked(2).db(op)?,
                sign_count: u64::try_from(sign_count).unwrap_or(0),
                transports: row
                    .try_get_unchecked::<Option<&str>, _>(4)
                    .db(op)?
                    .map(str::to_owned),
            })
        }

            async fn session_get_sql(pool: &$pool, id: &SessionId) -> Result<Option<SessionRecord>, Error> {
                const OP: &str = "get session";
                let row = sqlx::query(
                    "SELECT id, email, kind, principal, client_id, scopes, idp, created_at,
                            expires_at, revoked_at
                     FROM sessions WHERE id = ?",
                )
                .bind(id.as_str())
                .fetch_optional(pool)
                .await
                .db(OP)?;
                row.map(|row| session_from_row(&row, OP)).transpose()
            }

            async fn session_revoke_by_id_sql(pool: &$pool, id: &SessionId, now: Timestamp) -> Result<bool, Error> {
                const OP: &str = "revoke session";
                let result =
                    sqlx::query("UPDATE sessions SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL")
                        .bind(encode_ts(now))
                        .bind(id.as_str())
                        .execute(pool)
                        .await
                        .db(OP)?;
                Ok(result.rows_affected() > 0)
            }

            async fn oauth_request_create_sql(pool: &$pool, request: NewOAuthRequest) -> Result<(), Error> {
                const OP: &str = "create oauth request";
                sqlx::query(
                    "INSERT INTO oauth_requests
                        (id, client_id, client_source, client_snapshot, redirect_uri, scopes,
                         pkce_challenge, state, device_code_hash, user_code, poll_interval,
                         status, expires_at, created_at)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'pending', ?, ?)",
                )
                .bind(&request.id)
                .bind(&request.client_id)
                .bind(request.client_source.as_str())
                .bind(&request.client_snapshot)
                .bind(&request.redirect_uri)
                .bind(&request.scopes)
                .bind(&request.pkce_challenge)
                .bind(&request.state)
                .bind(request.device_code_hash.map(|hash| hash.to_vec()))
                .bind(&request.user_code)
                .bind(request.poll_interval)
                .bind(encode_ts(request.expires_at))
                .bind(encode_ts(request.created_at))
                .execute(pool)
                .await
                .db(OP)?;
                Ok(())
            }

            async fn oauth_request_approve_sql(
                pool: &$pool,
                id: &str,
                session_id: &SessionId,
                email: &Email,
                code_hash: Option<&[u8; 32]>,
                code_expires_at: Option<Timestamp>,
                now: Timestamp,
            ) -> Result<Option<OAuthRequestRecord>, Error> {
                const OP: &str = "approve oauth request";
                let status = if code_hash.is_some() {
                    OAuthRequestStatus::CodeIssued
                } else {
                    OAuthRequestStatus::Approved
                };
                let result = sqlx::query(
                    "UPDATE oauth_requests
                     SET status = ?, session_id = ?, approved_by = ?, approved_at = ?,
                         code_hash = ?, code_expires_at = ?
                     WHERE id = ? AND status = 'pending' AND expires_at > ?",
                )
                .bind(status.as_str())
                .bind(session_id.as_str())
                .bind(email.as_str())
                .bind(encode_ts(now))
                .bind(code_hash.map(|hash| hash.to_vec()))
                .bind(code_expires_at.map(encode_ts))
                .bind(id)
                .bind(encode_ts(now))
                .execute(pool)
                .await
                .db(OP)?;
                if result.rows_affected() == 0 {
                    return Ok(None);
                }
                oauth_request_by_str_sql(pool, "id", id).await
            }

            async fn oauth_request_deny_sql(
                pool: &$pool,
                id: &str,
                session_id: &SessionId,
                now: Timestamp,
            ) -> Result<Option<OAuthRequestRecord>, Error> {
                const OP: &str = "deny oauth request";
                let result = sqlx::query(
                    "UPDATE oauth_requests
                     SET status = 'denied', session_id = ?, approved_at = ?
                     WHERE id = ? AND status = 'pending' AND expires_at > ?",
                )
                .bind(session_id.as_str())
                .bind(encode_ts(now))
                .bind(id)
                .bind(encode_ts(now))
                .execute(pool)
                .await
                .db(OP)?;
                if result.rows_affected() == 0 {
                    return Ok(None);
                }
                oauth_request_by_str_sql(pool, "id", id).await
            }

            async fn oauth_request_consume_sql(
                pool: &$pool,
                id: &str,
                issued_session_id: &SessionId,
                now: Timestamp,
            ) -> Result<Option<OAuthRequestRecord>, Error> {
                const OP: &str = "consume oauth request";
                let result = sqlx::query(
                    "UPDATE oauth_requests
                     SET status = 'consumed', consumed_at = ?, issued_session_id = ?
                     WHERE id = ? AND status IN ('approved', 'code_issued') AND consumed_at IS NULL",
                )
                .bind(encode_ts(now))
                .bind(issued_session_id.as_str())
                .bind(id)
                .execute(pool)
                .await
                .db(OP)?;
                if result.rows_affected() == 0 {
                    return Ok(None);
                }
                oauth_request_by_str_sql(pool, "id", id).await
            }

            async fn oauth_request_touch_poll_sql(pool: &$pool, id: &str, at: Timestamp) -> Result<(), Error> {
                const OP: &str = "update oauth poll time";
                sqlx::query("UPDATE oauth_requests SET last_polled_at = ? WHERE id = ?")
                    .bind(encode_ts(at))
                    .bind(id)
                    .execute(pool)
                    .await
                    .db(OP)?;
                Ok(())
            }

            async fn oauth_client_create_sql(pool: &$pool, client: NewOAuthClient) -> Result<(), Error> {
                const OP: &str = "create oauth client";
                sqlx::query(
                    "INSERT INTO oauth_clients
                        (client_id, metadata, redirect_uris, registered_ip, created_at, updated_at)
                     VALUES (?, ?, ?, ?, ?, ?)",
                )
                .bind(&client.client_id)
                .bind(&client.metadata)
                .bind(&client.redirect_uris)
                .bind(&client.registered_ip)
                .bind(encode_ts(client.created_at))
                .bind(encode_ts(client.created_at))
                .execute(pool)
                .await
                .db(OP)?;
                Ok(())
            }

            async fn oauth_client_get_sql(
                pool: &$pool,
                client_id: &str,
            ) -> Result<Option<OAuthClientRecord>, Error> {
                const OP: &str = "get oauth client";
                let row = sqlx::query_as::<_, (String, String, String)>(
                    "SELECT client_id, metadata, redirect_uris FROM oauth_clients WHERE client_id = ?",
                )
                .bind(client_id)
                .fetch_optional(pool)
                .await
                .db(OP)?;
                Ok(row.map(|(client_id, metadata, redirect_uris)| OAuthClientRecord {
                    client_id,
                    metadata,
                    redirect_uris,
                }))
            }

            async fn oauth_client_count_sql(pool: &$pool) -> Result<u64, Error> {
                const OP: &str = "count oauth clients";
                let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM oauth_clients")
                    .fetch_one(pool)
                    .await
                    .db(OP)?;
                Ok(u64::try_from(count).unwrap_or(0))
            }

            async fn passkey_create_sql(pool: &$pool, passkey: NewPasskey) -> Result<(), Error> {
                const OP: &str = "create passkey";
                sqlx::query(
                    "INSERT INTO passkeys
                        (credential_id, email, public_key, sign_count, transports, aaguid, name,
                         created_at, last_used_at)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, NULL)",
                )
                .bind(&passkey.credential_id)
                .bind(passkey.email.as_str())
                .bind(&passkey.public_key)
                .bind(i64::try_from(passkey.sign_count).unwrap_or(0))
                .bind(&passkey.transports)
                .bind(&passkey.aaguid)
                .bind(&passkey.name)
                .bind(encode_ts(passkey.created_at))
                .execute(pool)
                .await
                .db(OP)?;
                Ok(())
            }

            async fn passkey_list_for_sql(pool: &$pool, email: &Email) -> Result<Vec<PasskeyRecord>, Error> {
                const OP: &str = "list passkeys";
                let rows = sqlx::query(
                    "SELECT credential_id, email, public_key, sign_count, transports
                     FROM passkeys WHERE email = ? ORDER BY created_at",
                )
                .bind(email.as_str())
                .fetch_all(pool)
                .await
                .db(OP)?;
                rows.iter().map(|row| passkey_from_row(row, OP)).collect()
            }

            async fn passkey_get_sql(pool: &$pool, credential_id: &str) -> Result<Option<PasskeyRecord>, Error> {
                const OP: &str = "get passkey";
                let row = sqlx::query(
                    "SELECT credential_id, email, public_key, sign_count, transports
                     FROM passkeys WHERE credential_id = ?",
                )
                .bind(credential_id)
                .fetch_optional(pool)
                .await
                .db(OP)?;
                row.as_ref()
                    .map(|row| passkey_from_row(row, OP))
                    .transpose()
            }

            async fn passkey_update_use_sql(
                pool: &$pool,
                credential_id: &str,
                sign_count: u64,
                now: Timestamp,
            ) -> Result<bool, Error> {
                const OP: &str = "update passkey use";
                let result = sqlx::query(
                    "UPDATE passkeys SET sign_count = ?, last_used_at = ? WHERE credential_id = ?",
                )
                .bind(i64::try_from(sign_count).unwrap_or(0))
                .bind(encode_ts(now))
                .bind(credential_id)
                .execute(pool)
                .await
                .db(OP)?;
                Ok(result.rows_affected() > 0)
            }

    };
}
