use crate::error::EngineError;
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;
fn store_error(code: &'static str, action: &str, source: impl std::fmt::Display) -> EngineError {
    EngineError::new(code, format!("could not {action}: {source}"))
}
pub struct Store {
    conn: Connection,
}
impl Store {
    pub fn open(path: &Path) -> Result<Self, EngineError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|source| store_error("storage_io", "create data directory", source))?;
        }
        let conn = Connection::open(path)
            .map_err(|source| store_error("storage_open", "open database", source))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;
             CREATE TABLE IF NOT EXISTS engine_state (
                 id INTEGER PRIMARY KEY CHECK (id = 1),
                 json TEXT NOT NULL,
                 updated_at TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS declarations (
                 id TEXT PRIMARY KEY,
                 token TEXT NOT NULL,
                 json TEXT NOT NULL
             );",
        )
        .map_err(|source| store_error("storage_schema", "initialize database", source))?;
        Ok(Self { conn })
    }
    pub fn load_state(&self) -> Result<Option<String>, EngineError> {
        self.conn
            .query_row("SELECT json FROM engine_state WHERE id = 1", [], |row| {
                row.get::<_, String>(0)
            })
            .optional()
            .map_err(|source| store_error("storage_read", "read state", source))
    }
    pub fn save_manifest_state(
        &self,
        json: &str,
        declarations: &[(String, String, String)],
    ) -> Result<(), EngineError> {
        let updated_at = mttx_domain::Timestamp::now().to_string();
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|source| store_error("storage_write", "start transaction", source))?;
        tx.execute("DELETE FROM declarations", [])
            .map_err(|source| store_error("storage_write", "clear declarations", source))?;
        for (id, token, declaration_json) in declarations {
            tx.execute(
                "INSERT INTO declarations (id, token, json) VALUES (?1, ?2, ?3)",
                params![id, token, declaration_json],
            )
            .map_err(|source| store_error("storage_write", "save declaration", source))?;
        }
        tx.execute(
            "INSERT INTO engine_state (id, json, updated_at) VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET json = excluded.json, updated_at = excluded.updated_at",
            params![json, updated_at],
        )
        .map_err(|source| store_error("storage_write", "save state", source))?;
        tx.commit()
            .map_err(|source| store_error("storage_write", "commit state", source))?;
        Ok(())
    }
    pub fn load_declarations(&self) -> Result<Vec<String>, EngineError> {
        let mut statement = self
            .conn
            .prepare("SELECT json FROM declarations")
            .map_err(|source| store_error("storage_read", "read declarations", source))?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|source| store_error("storage_read", "read declarations", source))?;
        rows.map(|row| {
            row.map_err(|source| store_error("storage_read", "read declaration", source))
        })
        .collect()
    }
}
