//! A fake Mattrax Cloud Services connection endpoint behind the `Egress` WebSocket seam.

use std::sync::Arc;

use base64::Engine as _;
use futures_util::{SinkExt as _, StreamExt as _};
use mttx_egress::{
    ConnectFuture, Egress, Policy, Request, ReqwestEgress, SendFuture, WebSocket, WebSocketRequest,
};
use mttx_services_sdk::signing::verify_auth;
use mttx_services_sdk::{
    Challenge, CloudInbound, CloudRequest, Handshake, Outcome, RequestFrame, ResponseFrame,
    ServerRequest, decode_cloud_inbound, encode,
};
use tokio::sync::{Mutex, mpsc};

/// Outbound HTTP goes to the real network; WebSockets reach this fake.
#[derive(Clone)]
pub struct FakeCloud {
    http: ReqwestEgress,
    accepted: Arc<Mutex<mpsc::UnboundedReceiver<CloudSocket>>>,
    connections: mpsc::UnboundedSender<CloudSocket>,
}

impl Default for FakeCloud {
    fn default() -> Self {
        mttx_api_backend::install_tls_provider();
        let (connections, accepted) = mpsc::unbounded_channel();
        Self {
            http: ReqwestEgress::new().expect("egress"),
            accepted: Arc::new(Mutex::new(accepted)),
            connections,
        }
    }
}

impl FakeCloud {
    pub fn new() -> Self {
        Self::default()
    }

    /// The next socket a server replica opened.
    pub async fn accept(&self) -> CloudSocket {
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            self.accepted.lock().await.recv().await
        })
        .await
        .expect("a replica connects within 10 s")
        .expect("the fake cloud is alive")
    }
}

impl Egress for FakeCloud {
    fn send(&self, policy: Policy, request: Request) -> SendFuture<'_> {
        self.http.send(policy, request)
    }

    fn connect(&self, _policy: Policy, request: WebSocketRequest) -> ConnectFuture<'_> {
        let (to_server, from_cloud) = futures_channel::mpsc::unbounded::<String>();
        let (to_cloud, from_server) = futures_channel::mpsc::unbounded::<String>();
        let socket = CloudSocket {
            url: request.url.to_string(),
            key_id: request
                .headers
                .get(mttx_services_sdk::KEY_ID_HEADER)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned),
            to_server,
            from_server,
            next_id: 0,
        };
        let connections = self.connections.clone();
        Box::pin(async move {
            connections
                .send(socket)
                .map_err(|_| mttx_egress::Error::new("the fake cloud is gone"))?;
            Ok(WebSocket {
                sink: Box::pin(
                    to_cloud.sink_map_err(|error| mttx_egress::Error::new(error.to_string())),
                ),
                stream: Box::pin(from_cloud.map(Ok)),
            })
        })
    }
}

/// One replica's socket, as Cloud Services' Durable Object sees it.
pub struct CloudSocket {
    pub url: String,
    /// The `X-Mattrax-Key-Id` header of the upgrade.
    pub key_id: Option<String>,
    to_server: futures_channel::mpsc::UnboundedSender<String>,
    from_server: futures_channel::mpsc::UnboundedReceiver<String>,
    next_id: u64,
}

impl CloudSocket {
    pub fn send_text(&self, text: String) {
        self.to_server
            .unbounded_send(text)
            .expect("the replica's socket is open");
    }

    /// The next frame the replica sends, answering every `ping` with `pong` as the
    /// Durable Object does.
    pub async fn recv(&mut self) -> Option<CloudInbound> {
        loop {
            let text =
                tokio::time::timeout(std::time::Duration::from_secs(10), self.from_server.next())
                    .await
                    .expect("the replica sends within 10 s")?;
            match decode_cloud_inbound(&text).expect("the replica sends readable frames") {
                CloudInbound::Ping => self.send_text(mttx_services_sdk::PONG.to_owned()),
                frame => return Some(frame),
            }
        }
    }

    /// Sends a challenge and checks the replica's `auth`. Returns the key ID it proved.
    pub async fn handshake(&mut self) -> String {
        let nonce = base64::engine::general_purpose::STANDARD.encode(rand_nonce());
        self.send_text(encode(&Handshake::Challenge(Challenge {
            nonce: nonce.clone(),
        })));
        match self.recv().await {
            Some(CloudInbound::Auth(auth)) => {
                let key_id = verify_auth(&auth, &nonce).expect("the auth signature verifies");
                assert_eq!(self.key_id.as_deref(), Some(key_id.as_str()));
                key_id
            }
            other => panic!("expected auth, got {other:?}"),
        }
    }

    /// The next request the replica sends.
    pub async fn request(&mut self) -> RequestFrame<ServerRequest> {
        loop {
            match self.recv().await {
                Some(CloudInbound::Request(request)) => return request,
                Some(CloudInbound::Response(_)) => {}
                other => panic!("expected a request, got {other:?}"),
            }
        }
    }

    /// Answers a request.
    pub fn respond(&self, id: &str, outcome: Outcome) {
        self.send_text(encode(&ResponseFrame {
            id: id.to_owned(),
            outcome,
        }));
    }

    /// Sends a request and waits for its response, skipping requests the replica sends meanwhile.
    pub async fn call(&mut self, request: CloudRequest) -> Outcome {
        self.next_id += 1;
        let id = format!("c{}", self.next_id);
        self.send_text(encode(&RequestFrame {
            id: id.clone(),
            request,
        }));
        loop {
            match self.recv().await {
                Some(CloudInbound::Response(response)) if response.id == id => {
                    return response.outcome;
                }
                Some(_) => {}
                None => panic!("the replica closed the socket"),
            }
        }
    }

    /// Closes the socket from Cloud Services' side.
    pub fn close(self) {}
}

fn rand_nonce() -> [u8; 32] {
    let mut nonce = [0u8; 32];
    mttx_domain::Entropy::fill_bytes(&mttx_domain::SystemEntropy, &mut nonce);
    nonce
}
