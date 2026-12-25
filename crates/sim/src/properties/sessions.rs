//! Sessions follow the IdP and the clock, and sign-out is immediate (02).

use crate::world::{Auth, Failure, MAX_SESSION_AGE, World};
use http::Method;
use serde_json::Value;

impl World {
    /// Sessions the server shouldn't accept as they stand: each is probed once,
    /// and the answer must match what the IdP and the clock say. A session too
    /// old, or one the IdP refused, has ended for good; one that needs a refresh
    /// while the IdP is down is a `503` and survives the outage.
    pub(super) async fn check_sessions(&mut self) -> Result<(), Failure> {
        let replica = self.steps % self.replicas.len();
        let mut probes = Vec::new();
        for (actor, sessions) in &self.actors {
            for (position, session) in sessions.iter().enumerate() {
                if !self.usable(*actor, session) {
                    probes.push((*actor, position, self.age(session)));
                }
            }
        }
        let mut ending = Vec::new();
        for (actor, position, age) in probes {
            let Some(session) = self
                .actors
                .get(&actor)
                .and_then(|sessions| sessions.get(position))
            else {
                continue;
            };
            let reply = self
                .call(
                    replica,
                    Method::GET,
                    "/api/v1/tenants",
                    Auth::Bearer(&session.credential),
                    None,
                )
                .await?;
            let code = reply.body.get("code").and_then(Value::as_str);
            if age > MAX_SESSION_AGE {
                if reply.status != 401 {
                    return Err(Failure::new(
                        "session-too-old",
                        format!(
                            "a session of {actor:?} {age}s old returned {} on replica {replica}",
                            reply.status
                        ),
                    ));
                }
                self.coverage.insert("session-too-old");
                ending.push((actor, position));
            } else if self.refreshing(session) {
                if reply.status != 503 || code != Some("session-refreshing") {
                    return Err(Failure::new(
                        "sessions-follow-idp",
                        format!(
                            "a session of {actor:?} needing a refresh ({age}s) that another request is refreshing returned {} {}",
                            reply.status, reply.body
                        ),
                    ));
                }
                self.coverage.insert("session-refreshing");
            } else if self.idp_down_for(replica) {
                if reply.status != 503 || code != Some("idp-unavailable") {
                    return Err(Failure::new(
                        "idp-outage",
                        format!(
                            "a session of {actor:?} needing a refresh ({age}s) returned {} {} while the IdP is down",
                            reply.status, reply.body
                        ),
                    ));
                }
                self.coverage.insert("idp-unavailable");
            } else if self.shared.idp.is_active(&actor.email()) {
                if reply.status != 200 {
                    return Err(Failure::new(
                        "sessions-follow-idp",
                        format!(
                            "a session of {actor:?} needing a refresh ({age}s) that replica {replica} can make returned {} {}",
                            reply.status, reply.body
                        ),
                    ));
                }
            } else {
                if reply.status != 401 {
                    return Err(Failure::new(
                        "sessions-follow-idp",
                        format!(
                            "a session of {actor:?}, whom the IdP removed, returned {} after {age}s on replica {replica}",
                            reply.status
                        ),
                    ));
                }
                self.coverage.insert("idp-refused");
                ending.push((actor, position));
            }
        }
        let (refreshes, refusals) = self.shared.idp.counts();
        if refreshes > 0 {
            self.coverage.insert("session-refreshed");
        }
        if refusals > 0 {
            self.coverage.insert("refresh-refused");
        }
        for (actor, position) in ending.into_iter().rev() {
            if let Some(sessions) = self.actors.get_mut(&actor) {
                let session = sessions.remove(position);
                self.ended.push((actor, session.credential));
            }
        }
        for (actor, credential) in &self.ended {
            let reply = self
                .call(
                    replica,
                    Method::GET,
                    "/api/v1/tenants",
                    Auth::Bearer(credential),
                    None,
                )
                .await?;
            if reply.status != 401 {
                return Err(Failure::new(
                    "session-ended",
                    format!(
                        "an ended session of {actor:?} returned {} on replica {replica}",
                        reply.status
                    ),
                ));
            }
        }
        Ok(())
    }

    /// A signed-out session fails on every replica.
    pub(super) async fn check_signed_out(&self) -> Result<(), Failure> {
        for (actor, credential) in &self.signed_out {
            for replica in 0..self.replicas.len() {
                let reply = self
                    .call(
                        replica,
                        Method::GET,
                        "/api/v1/tenants",
                        Auth::Bearer(credential),
                        None,
                    )
                    .await?;
                if reply.status != 401 {
                    return Err(Failure::new(
                        "sign-out-immediate",
                        format!(
                            "a session of {actor:?} signed out returned {} on replica {replica}",
                            reply.status
                        ),
                    ));
                }
            }
        }
        Ok(())
    }
}
