//! SQLite persistence for engine state, kept in app-private storage.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use crate::error::EngineError;

/// A small SQLite store with a single engine-state row and a declaration cache.
pub struct Store {
    conn: Connection,
}

impl Store {
    /// Open or create the database at `path`.
    pub fn open(path: &Path) -> Result<Self, EngineError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| {
                EngineError::new(
                    "storage_io",
                    format!("could not create data directory: {error}"),
                )
            })?;
        }
        let conn = Connection::open(path).map_err(|error| {
            EngineError::new("storage_open", format!("could not open database: {error}"))
        })?;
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
        .map_err(|error| {
            EngineError::new(
                "storage_schema",
                format!("could not initialize database: {error}"),
            )
        })?;
        Ok(Self { conn })
    }

    /// Load the persisted engine state JSON.
    pub fn load_state(&self) -> Result<Option<String>, EngineError> {
        self.conn
            .query_row("SELECT json FROM engine_state WHERE id = 1", [], |row| {
                row.get::<_, String>(0)
            })
            .optional()
            .map_err(|error| {
                EngineError::new("storage_read", format!("could not read state: {error}"))
            })
    }

    /// Atomically commit the manifest/state and its declaration cache.
    pub fn save_manifest_state(
        &self,
        json: &str,
        declarations: &[(String, String, String)],
    ) -> Result<(), EngineError> {
        let updated_at = mttx_domain::Timestamp::now().to_string();
        let tx = self.conn.unchecked_transaction().map_err(|error| {
            EngineError::new(
                "storage_write",
                format!("could not start transaction: {error}"),
            )
        })?;
        tx.execute("DELETE FROM declarations", [])
            .map_err(|error| {
                EngineError::new(
                    "storage_write",
                    format!("could not clear declarations: {error}"),
                )
            })?;
        for (id, token, declaration_json) in declarations {
            tx.execute(
                "INSERT INTO declarations (id, token, json) VALUES (?1, ?2, ?3)",
                params![id, token, declaration_json],
            )
            .map_err(|error| {
                EngineError::new(
                    "storage_write",
                    format!("could not save declaration: {error}"),
                )
            })?;
        }
        tx.execute(
            "INSERT INTO engine_state (id, json, updated_at) VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET json = excluded.json, updated_at = excluded.updated_at",
            params![json, updated_at],
        )
        .map_err(|error| {
            EngineError::new("storage_write", format!("could not save state: {error}"))
        })?;
        tx.commit().map_err(|error| {
            EngineError::new("storage_write", format!("could not commit state: {error}"))
        })?;
        Ok(())
    }

    /// Load cached declarations as JSON strings.
    pub fn load_declarations(&self) -> Result<Vec<String>, EngineError> {
        let mut statement =
            self.conn
                .prepare("SELECT json FROM declarations")
                .map_err(|error| {
                    EngineError::new(
                        "storage_read",
                        format!("could not read declarations: {error}"),
                    )
                })?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| {
                EngineError::new(
                    "storage_read",
                    format!("could not read declarations: {error}"),
                )
            })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|error| {
                EngineError::new(
                    "storage_read",
                    format!("could not read declaration: {error}"),
                )
            })?);
        }
        Ok(out)
    }
}
