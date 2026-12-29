//! Text keys and lookups compare byte-for-byte on every backend.

use super::*;

pub(crate) async fn run(depot: &Depot) {
    trailing_spaces_are_distinct(depot).await;
}

async fn trailing_spaces_are_distinct(depot: &Depot) {
    let base = format!("collation-{}", new_id::<TenantId>());
    let spaced = format!("{base} ");
    let first = ok(depot.pki_state_insert_if_absent(&spaced, "spaced").await);
    let second = ok(depot.pki_state_insert_if_absent(&base, "base").await);
    assert_eq!(first, "spaced");
    assert_eq!(second, "base");
    assert_eq!(
        ok(depot.pki_state_get(&spaced).await),
        Some("spaced".to_owned())
    );
    assert_eq!(
        ok(depot.pki_state_get(&base).await),
        Some("base".to_owned())
    );
}
