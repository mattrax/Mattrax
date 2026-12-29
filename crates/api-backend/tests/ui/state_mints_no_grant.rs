use mttx_api_backend::ApiState;

fn mint_from_state(state: &ApiState) {
    let _ = state.server.authority.background();
}

fn main() {}
