use crate::Expect;
use crate::android::{
    DeviceEnrollOutcome, DeviceListFilter, DeviceListPage, DeviceSyncOutcome, DeviceSyncUpdate,
    DeviceWake, NewDeviceEnrollment,
};
use crate::apple::{
    ApnsCertificate, ApnsImportSource, ApnsState, AppleApnsRecord, AppleAuthenticateInput,
    AppleAuthenticateOutcome, AppleCaRecord, AppleCertificateBinding, AppleIssuedCertificateRecord,
    AppleTokenUpdateInput, AppleUserChannelRecord, NewAppleApnsRequest, NewAppleCa,
    NewAppleIssuedCertificate, NewAppleUserChannel,
};
use crate::lifecycle::{CommandState, apply_sync_metadata};
use crate::{
    ActivationPlan, DeploymentApprove, DeploymentCreate, DeploymentPage, DeploymentRecord,
    DeviceActionCancelOutcome, DeviceActionCreateOutcome, DeviceActionListFilter, DeviceActionPage,
    DeviceActionRecord, DeviceDeleteOutcome, DevicePlatform, Error, NewDeployment, NewDeviceAction,
    NewTenant, Page, SecretRejection, TenantCreate,
};
use android_dm_policy::ManagementMode;
use android_dm_protocol::WakeReason;
use mttx_domain::Issue;
use mttx_domain::{
    Activation, Actor, ApnsId, CertificateId, Deployment, DeploymentId, DeploymentState, DeviceId,
    EnrollmentSessionId, Envelope, PolicyId, SecretDetail, SecretInfo, SecretName, SecretRef,
    SecretVersion, SecretVersionDetail, SecretVersionInfo, Sha256, Tenant, TenantId, Timestamp,
};
use mttx_domain::{Clock, Entropy};
use mttx_sql::{ConnectOptions, Dialect, Json, Pool, Transaction, sql_row};
use std::collections::BTreeSet;
use std::sync::Arc;

use crate::sql::*;

mod actions;
mod android;
mod apple;
mod audit;
mod audit_sql;
mod common;
mod deployments;
mod devices;
mod identity;
mod pki;
mod purge;
mod secrets;
mod tenants;

use actions::*;
use android::*;
pub use audit::{AuditCursor, AuditPage};
use common::*;
use deployments::*;
use devices::*;

const MIGRATIONS_MYSQL: &[(i64, &str)] = &[
    (1, include_str!("../../migrations/mysql/0001_init.sql")),
    (
        2,
        include_str!("../../migrations/mysql/0002_windows_bundle.sql"),
    ),
    (3, include_str!("../../migrations/mysql/0003_handoffs.sql")),
    (4, include_str!("../../migrations/mysql/0004_audit.sql")),
    (5, include_str!("../../migrations/mysql/0005_collation.sql")),
];
const MIGRATIONS_SQLITE: &[(i64, &str)] = &[
    (1, include_str!("../../migrations/sqlite/0001_init.sql")),
    (
        2,
        include_str!("../../migrations/sqlite/0002_windows_bundle.sql"),
    ),
    (3, include_str!("../../migrations/sqlite/0003_handoffs.sql")),
    (4, include_str!("../../migrations/sqlite/0004_audit.sql")),
];

/// A depot: Mattrax's metadata in one SQL database, SQLite or MySQL.
///
/// Each method is one domain operation run as a single transaction.
#[derive(Clone)]
pub struct Depot {
    pool: Pool,
    clock: Arc<dyn Clock>,
    entropy: Arc<dyn Entropy>,
}

impl std::fmt::Debug for Depot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Depot")
            .field("pool", &self.pool)
            .finish_non_exhaustive()
    }
}

impl Depot {
    /// Opens the database named by a URL, applying migrations.
    ///
    /// The URL is `sqlite:` (a file path, or `sqlite::memory:`) or `mysql:`.
    /// Missing SQLite files are created. `clock` stamps the rows the depot writes,
    /// and `entropy` mints their identifiers.
    pub async fn connect(
        url: &str,
        clock: Arc<dyn Clock>,
        entropy: Arc<dyn Entropy>,
    ) -> Result<Self, Error> {
        let scheme = url.split_once(':').map_or("", |(scheme, _)| scheme);
        if scheme != "sqlite" && scheme != "mysql" {
            return Err(Error::backend(
                "connect to depot",
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!(
                        "MATTRAX_DATABASE_URL must start with sqlite: or mysql:, found scheme '{scheme}'"
                    ),
                ),
            ));
        }
        Self::open(url, clock, entropy, ConnectOptions::default()).await
    }

    /// Like [`connect`](Self::connect), but every SQLite connection runs on the calling
    /// task instead of its own thread. The deterministic simulation uses this.
    #[cfg(feature = "sqlite")]
    pub async fn connect_sqlite_same_thread(
        url: &str,
        clock: Arc<dyn Clock>,
        entropy: Arc<dyn Entropy>,
    ) -> Result<Self, Error> {
        Self::open(
            url,
            clock,
            entropy,
            ConnectOptions {
                same_thread: true,
                ..ConnectOptions::default()
            },
        )
        .await
    }

    /// Like [`connect_sqlite_same_thread`](Self::connect_sqlite_same_thread), reporting every
    /// commit to `gate`, which may refuse later statements. The simulation uses it to
    /// crash a request right after a commit.
    #[cfg(feature = "sqlite")]
    pub async fn connect_sqlite_same_thread_gated(
        url: &str,
        clock: Arc<dyn Clock>,
        entropy: Arc<dyn Entropy>,
        gate: Arc<dyn mttx_sql::sqlite::CommitGate>,
    ) -> Result<Self, Error> {
        let options = ConnectOptions {
            same_thread: true,
            gate: Some(gate),
        };
        Self::open(url, clock, entropy, options).await
    }

    /// The backend name, `"sqlite"` or `"mysql"`.
    pub fn kind(&self) -> &'static str {
        match self.pool.dialect() {
            Dialect::Sqlite => "sqlite",
            Dialect::Mysql => "mysql",
        }
    }

    /// The connection pool, for tests and the simulation that read rows the depot
    /// methods don't expose.
    pub fn pool(&self) -> &Pool {
        &self.pool
    }

    async fn open(
        url: &str,
        clock: Arc<dyn Clock>,
        entropy: Arc<dyn Entropy>,
        options: ConnectOptions,
    ) -> Result<Self, Error> {
        op("connect to depot", async {
            let pool = Pool::connect(url, options).await?;
            let depot = Self {
                pool,
                clock,
                entropy,
            };
            depot.migrate().await?;
            Ok(depot)
        })
        .await
    }

    async fn migrate(&self) -> Result<(), Error> {
        op("migrate depot", async {
            let dialect = self.pool.dialect();
            let (create_migrations, migrations) = match dialect {
                Dialect::Sqlite => (
                    "CREATE TABLE IF NOT EXISTS schema_migrations (
                    version INTEGER PRIMARY KEY,
                    applied_at TEXT NOT NULL
                )",
                    MIGRATIONS_SQLITE,
                ),
                Dialect::Mysql => (
                    "CREATE TABLE IF NOT EXISTS schema_migrations (
                    version BIGINT PRIMARY KEY,
                    applied_at VARCHAR(40) NOT NULL
                ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_bin",
                    MIGRATIONS_MYSQL,
                ),
            };
            mttx_sql::query(create_migrations)
                .execute(&self.pool)
                .await?;

            let applied: Vec<(i64,)> = mttx_sql::query("SELECT version FROM schema_migrations")
                .fetch_all(&self.pool)
                .await?;
            let applied: BTreeSet<i64> = applied.into_iter().map(|(version,)| version).collect();

            for (version, sql) in migrations {
                if applied.contains(version) {
                    continue;
                }
                let mut tx = self.pool.begin().await?;
                mttx_sql::raw_sql(sql).execute(&mut tx).await?;
                mttx_sql::query(
                    "INSERT INTO schema_migrations (version, applied_at) VALUES (?, ?)",
                )
                .bind(*version)
                .bind(self.clock.now())
                .execute(&mut tx)
                .await?;
                tx.commit().await?;
            }
            if dialect == Dialect::Sqlite {
                mttx_sql::query("PRAGMA optimize")
                    .execute(&self.pool)
                    .await?;
            }
            Ok(())
        })
        .await
    }

    /// Check that the database is reachable and usable.
    pub async fn health(&self) -> Result<(), Error> {
        op("check depot", async {
            mttx_sql::query("SELECT 1")
                .fetch_one::<(i64,)>(&self.pool)
                .await?;
            Ok(())
        })
        .await
    }
}
