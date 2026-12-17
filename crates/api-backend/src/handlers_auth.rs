//! Auth handlers: email sign-in, sessions and personal tokens.

use std::sync::Arc;

use mttx_api::{
    AccountCaller, AccountRead, Auth, CREATE_TOKEN, CreateTokenRequest, DELETE_TOKEN, GET_SESSION,
    LIST_TOKENS, LOGOUT, LogoutRequest, Problem, REFRESH_SESSION, RefreshRequest, START_LOGIN,
    SessionInfo, StartLoginResponse, TokenList, VERIFY_LOGIN,
};
use mttx_depot::{
    LoginVerify, NewLogin, NewPersonalToken, NewSession as DepotNewSession, NextSessionTokens,
    RefreshProof, SessionRefresh,
};
use mttx_domain::{
    Account, LoginId, NewApiToken, NewSession, SessionId, Timestamp, TokenId, TokenPair,
};
use ruse::{Body, Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;

use crate::auth::{AccountScopeLayer, PublicLayer, internal, problem, problem_with};
use crate::crypto::{self, TokenPrefix};
use crate::state::{ApiState, RATE_WINDOW};

pub fn auth(state: Arc<ApiState>) -> Group<Auth> {
    Group::<Auth>::new()
        .annotate(OpenAPI::Description(
            "Sign-in, sessions and personal tokens.",
        ))
        .with(start_login(Arc::clone(&state)))
        .with(verify_login(Arc::clone(&state)))
        .with(refresh_session(Arc::clone(&state)))
        .with(logout(Arc::clone(&state)))
        .with(get_session(Arc::clone(&state)))
        .with(list_tokens(Arc::clone(&state)))
        .with(create_token(Arc::clone(&state)))
        .with(delete_token(state))
}

fn no_content() -> http::Response<Body> {
    http::Response::builder()
        .status(StatusCode::NO_CONTENT)
        .body(Body::empty())
        .unwrap_or_else(|_| http::Response::new(Body::empty()))
}

fn start_login(state: Arc<ApiState>) -> Handled<Auth> {
    START_LOGIN.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let Some(mailer) = state.mailer.clone() else {
                return Err(problem(
                    StatusCode::FORBIDDEN,
                    "email-login-disabled",
                    "email sign-in is disabled on this server",
                ));
            };
            let email = req.payload.email.clone();

            if let Err(retry) =
                state
                    .limits
                    .check(&format!("email:{}", email.as_str()), 5, RATE_WINDOW)
            {
                let retry = retry.to_string();
                return Err(problem_with(
                    Problem::new(
                        StatusCode::TOO_MANY_REQUESTS,
                        "too-many-requests",
                        "too many sign-in emails requested for this address",
                    ),
                    &[("retry-after", retry.as_str())],
                ));
            }
            let ip = req
                .raw()
                .headers
                .get("x-forwarded-for")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.split(',').next())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or("unknown")
                .to_owned();
            if let Err(retry) = state.limits.check(&format!("ip:{ip}"), 20, RATE_WINDOW) {
                let retry = retry.to_string();
                return Err(problem_with(
                    Problem::new(
                        StatusCode::TOO_MANY_REQUESTS,
                        "too-many-requests",
                        "too many sign-in requests from this address",
                    ),
                    &[("retry-after", retry.as_str())],
                ));
            }

            let login_id = LoginId::generate();
            let code = crypto::generate_login_code();
            let now = Timestamp::now();
            let expires_at = now.add_minutes(10);
            let code_hmac = state.crypto.login_code_hmac(&login_id, &code);

            state
                .depot
                .login_create(NewLogin {
                    id: login_id.clone(),
                    email: email.clone(),
                    code_hmac,
                    created_at: now,
                    expires_at,
                })
                .await
                .map_err(internal)?;

            let login_id_response = login_id.clone();
            tokio::spawn(async move {
                if let Err(error) = mailer.send_code(&email, &code).await {
                    eprintln!("could not send sign-in code: {error}");
                }
            });

            Ok(Responses::new(StartLoginResponse {
                login_id: login_id_response,
                expires_at,
            }))
        }
    })
}

fn verify_login(state: Arc<ApiState>) -> Handled<Auth> {
    VERIFY_LOGIN.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let login_id = req.path.login_id.clone();
            let code = req.payload.code.trim().to_owned();
            let hmac = state.crypto.login_code_hmac(&login_id, &code);

            match state
                .depot
                .login_verify(&login_id, &hmac)
                .await
                .map_err(internal)?
            {
                LoginVerify::Verified { email } => {
                    let now = Timestamp::now();
                    let session_id = SessionId::generate();
                    let refresh_id = TokenId::generate();
                    let access_id = TokenId::generate();
                    let refresh_secret = crypto::generate_secret();
                    let access_secret = crypto::generate_secret();
                    let refresh_token =
                        crypto::format_token(TokenPrefix::Refresh, &refresh_id, &refresh_secret);
                    let access_token =
                        crypto::format_token(TokenPrefix::Access, &access_id, &access_secret);
                    let session_expires_at = now.add_days(30);
                    let access_expires_at = now.add_minutes(15);

                    state
                        .depot
                        .session_create(DepotNewSession {
                            email: email.clone(),
                            session_id,
                            refresh_id,
                            refresh_secret_sha256: crypto::hash_secret(&refresh_secret),
                            access_id,
                            access_secret_sha256: crypto::hash_secret(&access_secret),
                            created_at: now,
                            session_expires_at,
                            access_expires_at,
                        })
                        .await
                        .map_err(internal)?;

                    Ok(Responses::new(NewSession {
                        account: Account { email },
                        tokens: TokenPair {
                            access_token,
                            refresh_token,
                            access_expires_at,
                            refresh_expires_at: session_expires_at,
                        },
                    }))
                }
                LoginVerify::WrongCode { attempts_left } => Err(problem_with(
                    Problem::new(
                        StatusCode::UNAUTHORIZED,
                        "wrong-code",
                        "the sign-in code is incorrect",
                    )
                    .with_attempts_left(attempts_left),
                    &[],
                )),
                LoginVerify::Gone => Err(problem(
                    StatusCode::GONE,
                    "login-gone",
                    "this sign-in attempt has expired or been used",
                )),
            }
        }
    })
}

fn refresh_session(state: Arc<ApiState>) -> Handled<Auth> {
    REFRESH_SESSION.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let RefreshRequest { refresh_token } = req.payload;
            let Some(parsed) = crypto::parse_token(&refresh_token) else {
                return Err(problem(
                    StatusCode::UNAUTHORIZED,
                    "invalid-refresh-token",
                    "the refresh token is not valid",
                ));
            };
            if parsed.kind != TokenPrefix::Refresh {
                return Err(problem(
                    StatusCode::UNAUTHORIZED,
                    "invalid-refresh-token",
                    "the refresh token is not valid",
                ));
            }

            let now = Timestamp::now();
            let next_refresh_id = TokenId::generate();
            let next_access_id = TokenId::generate();
            let next_refresh_secret = crypto::generate_secret();
            let next_access_secret = crypto::generate_secret();
            let refresh_token =
                crypto::format_token(TokenPrefix::Refresh, &next_refresh_id, &next_refresh_secret);
            let access_token =
                crypto::format_token(TokenPrefix::Access, &next_access_id, &next_access_secret);
            let access_expires_at = now.add_minutes(15);
            let refresh_expires_at = now.add_days(30);

            match state
                .depot
                .session_refresh(
                    RefreshProof {
                        refresh_id: parsed.id,
                        secret_sha256: crypto::hash_secret(&parsed.secret),
                        now,
                    },
                    NextSessionTokens {
                        next_refresh_id,
                        next_refresh_secret_sha256: crypto::hash_secret(&next_refresh_secret),
                        next_refresh_expires_at: refresh_expires_at,
                        next_access_id,
                        next_access_secret_sha256: crypto::hash_secret(&next_access_secret),
                        next_access_expires_at: access_expires_at,
                        now,
                    },
                )
                .await
                .map_err(internal)?
            {
                SessionRefresh::Rotated { .. } => Ok(Responses::new(TokenPair {
                    access_token,
                    refresh_token,
                    access_expires_at,
                    refresh_expires_at,
                })),
                SessionRefresh::Reused => Err(problem(
                    StatusCode::UNAUTHORIZED,
                    "refresh-token-reused",
                    "the refresh token was already used; sign in again",
                )),
                SessionRefresh::Invalid => Err(problem(
                    StatusCode::UNAUTHORIZED,
                    "invalid-refresh-token",
                    "the refresh token is invalid or expired",
                )),
            }
        }
    })
}

fn logout(state: Arc<ApiState>) -> Handled<Auth> {
    LOGOUT.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let LogoutRequest { refresh_token } = req.payload;
            if let Some(parsed) = crypto::parse_token(&refresh_token)
                && parsed.kind == TokenPrefix::Refresh
            {
                let _ = state
                    .depot
                    .session_revoke(RefreshProof {
                        refresh_id: parsed.id,
                        secret_sha256: crypto::hash_secret(&parsed.secret),
                        now: Timestamp::now(),
                    })
                    .await;
            }
            Ok(Responses::raw(no_content()))
        }
    })
}

fn get_session(state: Arc<ApiState>) -> Handled<Auth> {
    let layer = AccountScopeLayer::<AccountRead>::new(&state);
    GET_SESSION.handle_with((layer,), move |req| {
        let _state = Arc::clone(&state);
        async move {
            let caller: &AccountCaller<AccountRead> = req.provided.get();
            Ok(Responses::new(SessionInfo {
                account: Account {
                    email: caller.email().clone(),
                },
                token: caller.token().clone(),
            }))
        }
    })
}

fn list_tokens(state: Arc<ApiState>) -> Handled<Auth> {
    let layer = AccountScopeLayer::<AccountRead>::new(&state);
    LIST_TOKENS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let caller: &AccountCaller<AccountRead> = req.provided.get();
            let items = state
                .depot
                .personal_token_list(caller.email())
                .await
                .map_err(internal)?;
            Ok(Responses::new(TokenList { items }))
        }
    })
}

fn create_token(state: Arc<ApiState>) -> Handled<Auth> {
    let layer = AccountScopeLayer::<AccountRead>::new(&state);
    CREATE_TOKEN.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let caller: &AccountCaller<AccountRead> = req.provided.get();
            let CreateTokenRequest { name, expires_at } = req.payload;
            let name = name.trim().to_owned();
            if name.is_empty() || name.len() > 100 {
                return Err(problem_with(
                    Problem::new(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "invalid-token",
                        "token name must be between 1 and 100 characters",
                    ),
                    &[],
                ));
            }
            let now = Timestamp::now();
            let max = now.add_days(365);
            let expires_at = expires_at.unwrap_or(max);
            if expires_at <= now || expires_at > max {
                return Err(problem_with(
                    Problem::new(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "invalid-token",
                        "token expiry must be in the future and at most one year away",
                    ),
                    &[],
                ));
            }

            let id = TokenId::generate();
            let secret = crypto::generate_secret();
            let token = crypto::format_token(TokenPrefix::Personal, &id, &secret);
            let info = state
                .depot
                .personal_token_create(NewPersonalToken {
                    id,
                    email: caller.email().clone(),
                    name,
                    secret_sha256: crypto::hash_secret(&secret),
                    created_at: now,
                    expires_at,
                })
                .await
                .map_err(internal)?;
            Ok(Responses::new(NewApiToken { info, token }))
        }
    })
}

fn delete_token(state: Arc<ApiState>) -> Handled<Auth> {
    let layer = AccountScopeLayer::<AccountRead>::new(&state);
    DELETE_TOKEN.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let caller: &AccountCaller<AccountRead> = req.provided.get();
            let deleted = state
                .depot
                .personal_token_delete(caller.email(), &req.path.id)
                .await
                .map_err(internal)?;
            if deleted {
                Ok(Responses::raw(no_content()))
            } else {
                Err(problem(
                    StatusCode::NOT_FOUND,
                    "token-not-found",
                    "token not found",
                ))
            }
        }
    })
}
