use super::*;

pub(super) fn set_json_str(
    object: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: Option<&str>,
) {
    match value {
        Some(value) => {
            object.insert(key.to_owned(), serde_json::Value::String(value.to_owned()));
        }
        None => {
            object.remove(key);
        }
    }
}

pub(super) fn json_opt_str(value: &serde_json::Value, key: &str) -> Option<String> {
    value
        .as_object()
        .and_then(|object| object.get(key))
        .and_then(|value| value.as_str())
        .map(str::to_owned)
}

pub(super) fn json_opt_bool(value: &serde_json::Value, key: &str) -> Option<bool> {
    value
        .as_object()
        .and_then(|object| object.get(key))
        .and_then(|value| value.as_bool())
}

pub(super) async fn begin_tx(pool: &Pool) -> Result<Transaction, Error> {
    Ok(pool.begin().await?)
}

pub(super) fn page_limit(requested: u32) -> usize {
    requested.clamp(1, 100) as usize
}

/// Splits a fetched page of `limit + 1` rows. The cursor is taken from the last row kept.
pub(super) fn split_page<T, C>(
    mut rows: Vec<T>,
    limit: usize,
    cursor: impl Fn(&T) -> C,
) -> (Vec<T>, Option<C>) {
    if rows.len() <= limit {
        return (rows, None);
    }
    rows.truncate(limit);
    let next = rows.last().map(cursor);
    (rows, next)
}
