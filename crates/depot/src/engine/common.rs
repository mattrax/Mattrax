use super::*;

pub(super) fn row_text<'r>(
    row: &'r mttx_sql::Row,
    index: usize,
    operation: &'static str,
) -> Result<&'r str, Error> {
    row.get(index).db(operation)
}

pub(super) fn row_opt_text<'r>(
    row: &'r mttx_sql::Row,
    index: usize,
    operation: &'static str,
) -> Result<Option<&'r str>, Error> {
    row.get(index).db(operation)
}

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

pub(super) async fn begin_tx(pool: &Pool, operation: &'static str) -> Result<Transaction, Error> {
    pool.begin().await.db(operation)
}
