//! The handle to this replica's Cloud Services connection: its status, the calls it
//! queues for the connection, its cached signing key and its client secret. The
//! connection itself runs in `services`.

use mttx_depot::Depot;
use mttx_domain::Entropy;
use mttx_services_sdk::{Outcome, ServerRequest, SigningKey};

use crate::util::crypto::SecretCrypto;
use tokio::sync::{Mutex, OnceCell, mpsc, oneshot, watch};

/// Where the server key lives in `pki_state`, encrypted with the server's secret key.
pub const SERVER_KEY_STATE: &str = "services/server_key";
const SERVER_KEY_PURPOSE: &str = "mattrax services server key";
/// What this replica last learnt from Cloud Services.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// The socket is open and Cloud Services answered `hello`.
    pub connected: bool,
    /// Cloud Services' last `hello` said this server is hosted on Mattrax Cloud.
    pub hosted: bool,
}

pub(crate) struct Call {
    pub(crate) request: ServerRequest,
    pub(crate) reply: oneshot::Sender<Outcome>,
}

/// Why Cloud Services didn't answer a request.
#[derive(Debug)]
pub enum CallError {
    /// This replica isn't connected to Cloud Services.
    NotConnected,
    /// Cloud Services refused, or didn't answer in time.
    Refused {
        code: String,
        message: String,
    },
    Internal(String),
}

/// The handle handlers use to reach this replica's connection.
pub struct Services {
    status: watch::Sender<Status>,
    calls: mpsc::UnboundedSender<Call>,
    receiver: Mutex<Option<mpsc::UnboundedReceiver<Call>>>,
    key: OnceCell<SigningKey>,
    client_secret: watch::Sender<Option<String>>,
}

impl std::fmt::Debug for Services {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Services")
            .field("status", &*self.status.borrow())
            .finish_non_exhaustive()
    }
}

impl Default for Services {
    fn default() -> Self {
        let (calls, receiver) = mpsc::unbounded_channel();
        Self {
            status: watch::Sender::new(Status::default()),
            calls,
            receiver: Mutex::new(Some(receiver)),
            key: OnceCell::new(),
            client_secret: watch::Sender::new(None),
        }
    }
}

impl Services {
    /// Queues a request for the connection, failing when it isn't connected.
    pub(crate) fn enqueue(
        &self,
        request: ServerRequest,
    ) -> Result<oneshot::Receiver<Outcome>, CallError> {
        if !self.status().connected {
            return Err(CallError::NotConnected);
        }
        let (reply, answer) = oneshot::channel();
        self.calls
            .send(Call { request, reply })
            .map_err(|_| CallError::NotConnected)?;
        Ok(answer)
    }

    pub(crate) fn mark_disconnected(&self) {
        self.status.send_modify(|status| status.connected = false);
    }

    pub(crate) fn set_status(&self, status: Status) {
        self.status.send_replace(status);
    }

    pub(crate) async fn take_calls(&self) -> Option<mpsc::UnboundedReceiver<Call>> {
        self.receiver.lock().await.take()
    }

    pub fn status(&self) -> Status {
        *self.status.borrow()
    }

    /// The secret this server authenticates with as its Mattrax SSO client, from
    /// Cloud Services' last `hello` reply on this replica.
    pub fn client_secret(&self) -> Option<String> {
        self.client_secret.borrow().clone()
    }

    pub(crate) fn set_key(&self, key: SigningKey) {
        let _ = self.key.set(key);
    }

    /// Keeps the Mattrax SSO client secret a `hello` reply carried.
    pub fn set_client_secret(&self, secret: String) {
        self.client_secret.send_replace(Some(secret));
    }

    /// Waits until the connection's status satisfies `ready`.
    pub async fn wait_for(&self, ready: impl Fn(&Status) -> bool) {
        let mut receiver = self.status.subscribe();
        let _ = receiver.wait_for(ready).await;
    }

    /// The server key, generated and stored the first time any replica needs it.
    pub async fn server_key(
        &self,
        depot: &Depot,
        crypto: &SecretCrypto,
        entropy: &dyn Entropy,
    ) -> Result<SigningKey, String> {
        self.key
            .get_or_try_init(|| load_key(depot, crypto, entropy))
            .await
            .cloned()
    }
}

/// The server key, loaded or created before the state is built, so Mattrax SSO
/// knows its client ID.
pub async fn load_key(
    depot: &Depot,
    crypto: &SecretCrypto,
    entropy: &dyn Entropy,
) -> Result<SigningKey, String> {
    let stored = match depot
        .pki_state_get(SERVER_KEY_STATE)
        .await
        .map_err(|error| error.to_string())?
    {
        Some(value) => value,
        None => {
            let key = SigningKey::generate(entropy);
            let der = key.to_pkcs8_der().map_err(|error| error.to_string())?;
            let sealed = crypto
                .encrypt_bytes(SERVER_KEY_PURPOSE, &der)
                .map_err(|error| error.to_string())?;
            depot
                .pki_state_insert_if_absent(SERVER_KEY_STATE, &sealed)
                .await
                .map_err(|error| error.to_string())?
        }
    };
    let der = crypto
        .decrypt_bytes(SERVER_KEY_PURPOSE, &stored)
        .map_err(|error| format!("could not decrypt the server key: {error}"))?;
    SigningKey::from_pkcs8_der(&der).map_err(|error| error.to_string())
}
