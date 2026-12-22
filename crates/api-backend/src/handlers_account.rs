use std::sync::Arc;

use mttx_api::AccountCaller;
use mttx_api::{AccountRead, GET_ME, Me, MeInfo, normalize_granted_scopes};
use mttx_domain::Account;
use ruse::{Group, Handled, Responses};
use ruse_openapi::OpenAPI;

use crate::auth::AccountScopeLayer;
use crate::http_util::OrInternal as _;
use crate::state::ApiState;

pub fn me(state: Arc<ApiState>) -> Group<Me> {
    Group::<Me>::new()
        .annotate(OpenAPI::Description("The signed-in account."))
        .with(get_me(state))
}

fn get_me(state: Arc<ApiState>) -> Handled<Me> {
    let layer = AccountScopeLayer::<AccountRead>::any_identity(&state);
    GET_ME.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let caller: &AccountCaller<AccountRead> = req.provided.get();
            let session = match caller.session() {
                Some(id) => state.depot.session_get(id).await.or_internal()?,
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
        }
    })
}
