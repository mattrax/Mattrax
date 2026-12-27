use super::*;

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
