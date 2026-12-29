//! Sessions follow the IdP and the clock, and sign-out is immediate (02).

use crate::base::failure::{Auth, Failure};
use crate::world::{MAX_SESSION_AGE, World};
use http::Method;

impl World {
    /// Sessions the server shouldn't accept as they stand: each is probed once,
    /// and the answer must match what the IdP and the clock say. A session too
    /// old, or one the IdP refused, has ended for good; one that needs a refresh
    /// while the IdP is down is a `503` and survives the outage.
    pub(super) async fn check_sessions(&mut self) -> Result<(), Failure> {
        let replica = self.env.steps() % self.env.replica_count();
        let mut probes = Vec::new();
        for (actor, sessions) in self.env.sessions() {
            for (position, session) in sessions.iter().enumerate() {
                if !self.env.usable(*actor, session.view()) {
                    probes.push((*actor, position, self.env.age(session.view())));
                }
            }
        }
        let mut ending = Vec::new();
        for (actor, position, age) in probes {
            let Some(session) = self
                .env
                .sessions_of(actor)
                .and_then(|sessions| sessions.get(position))
            else {
                continue;
            };
            let reply = self
                .env
                .call(
                    &self.services.fake,
                    replica,
                    Method::GET,
                    "/api/v1/tenants",
                    Auth::Bearer(&session.credential),
                    None,
                )
                .await?;
            let code = reply.code();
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
                self.env.cover("session-too-old");
                ending.push((actor, position));
            } else if self.env.refreshing(session.view()) {
                if reply.status != 503 || code != Some("session-refreshing") {
                    return Err(Failure::new(
                        "sessions-follow-idp",
                        format!(
                            "a session of {actor:?} needing a refresh ({age}s) that another request is refreshing returned {} {}",
                            reply.status, reply.body
                        ),
                    ));
                }
                self.env.cover("session-refreshing");
            } else if self.env.idp_down_for(replica) {
                if reply.status != 503 || code != Some("idp-unavailable") {
                    return Err(Failure::new(
                        "idp-outage",
                        format!(
                            "a session of {actor:?} needing a refresh ({age}s) returned {} {} while the IdP is down",
                            reply.status, reply.body
                        ),
                    ));
                }
                self.env.cover("idp-unavailable");
            } else if self.env.idp().is_active(actor.email().as_str()) {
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
                self.env.cover("idp-refused");
                ending.push((actor, position));
            }
        }
        let (refreshes, refusals) = self.env.idp().counts();
        if refreshes > 0 {
            self.env.cover("session-refreshed");
        }
        if refusals > 0 {
            self.env.cover("refresh-refused");
        }
        for (actor, position) in ending.into_iter().rev() {
            if let Some(sessions) = self.env.sessions_mut(actor) {
                let session = sessions.remove(position);
                self.env.end_session(actor, session.credential);
            }
        }
        for (actor, credential) in self.env.ended_sessions() {
            let reply = self
                .env
                .call(
                    &self.services.fake,
                    replica,
                    Method::GET,
                    "/api/v1/tenants",
                    Auth::Bearer(&credential),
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
        for (actor, credential) in self.env.signed_out_sessions() {
            for replica in 0..self.env.replica_count() {
                let reply = self
                    .env
                    .call(
                        &self.services.fake,
                        replica,
                        Method::GET,
                        "/api/v1/tenants",
                        Auth::Bearer(&credential),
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
