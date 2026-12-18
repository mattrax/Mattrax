//! Account handlers.

use std::sync::Arc;

use mttx_api::{AccountCaller, AccountRead, GET_ME, Me, MeInfo, normalize_granted_scopes};
use mttx_domain::Account;
use ruse::{Group, Handled, Responses};
use ruse_openapi::OpenAPI;

use crate::auth::{AccountScopeLayer, internal};
use crate::http_util::with_state;
use crate::state::ApiState;

pub fn me(state: Arc<ApiState>) -> Group<Me> {
    Group::<Me>::new()
        .annotate(OpenAPI::Description("The signed-in account."))
        .with(get_me(state))
}

fn get_me(state: Arc<ApiState>) -> Handled<Me> {
    let layer = AccountScopeLayer::<AccountRead>::new(&state);
    GET_ME.handle_with(
        (layer,),
        with_state!(state, |state, req| {
            let caller: &AccountCaller<AccountRead> = req.provided.get();
            let session = match caller.session() {
                Some(id) => state.depot.session_get(id).await.map_err(internal)?,
                None => None,
            };
            let scopes = session
                .as_ref()
                .map(|s| normalize_granted_scopes(s.scope_list()))
                .unwrap_or_default();
            let client_id = session.as_ref().map(|s| s.client_id.clone());
            Ok(Responses::new(MeInfo {
                account: Account {
                    email: caller.email().clone(),
                },
                token: caller.token().clone(),
                scopes,
                client_id,
            }))
        }),
    )
}
