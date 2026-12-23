//! Stored state is a machine state, and transitions are legal (14); deleted
//! tenants are gone.

use crate::actions::Actor;
use crate::world::{Auth, Failure, World};
use http::Method;
use serde_json::Value;

impl World {
    /// A deleted or purged tenant is gone for everyone: it answers no one and
    /// lists for no one.
    pub(crate) async fn check_gone(&self, replica: usize, tenant: usize) -> Result<(), Failure> {
        let model = &self.tenants[tenant];
        for actor in Actor::ALL {
            let Some(credential) = self.first_credential(actor) else {
                continue;
            };
            let reply = self
                .call(
                    replica,
                    Method::GET,
                    &format!("/api/v1/tenants/{}", model.id),
                    Auth::Bearer(credential),
                    None,
                )
                .await?;
            if reply.status != 404 && reply.status != 403 {
                return Err(Failure::new(
                    "deleted-is-gone",
                    format!(
                        "deleted tenant {} answered {actor:?} with {} {}",
                        model.id, reply.status, reply.body
                    ),
                ));
            }
        }
        Ok(())
    }

    pub(crate) async fn check_core(&mut self) -> Result<(), Failure> {
        let observed = std::mem::take(&mut *self.observed.borrow_mut());
        if let Some(illegal) = observed.iter().find(|transition| !transition.legal) {
            return Err(Failure::new(
                "legal-transitions",
                format!(
                    "{} moved {:?}, which its transitions table doesn't allow",
                    illegal.machine, illegal.row
                ),
            ));
        }
        if !observed.is_empty() {
            self.coverage.insert("transitions-observed");
        }
        self.check_stored_states().await
    }

    /// Every stored state names a variant of its machine's state, and its data
    /// is a JSON object.
    async fn check_stored_states(&self) -> Result<(), Failure> {
        let pool = self.sqlite.pool();
        let fail = |detail: String| Failure::new("stored-states-parse", detail);
        let devices: Vec<(String, String, String)> =
            mttx_sql::query_as("SELECT id, platform, state FROM devices")
                .fetch_all(pool)
                .await
                .map_err(|error| fail(error.to_string()))?;
        for (id, platform, state) in devices {
            let parses = match platform.as_str() {
                "android" => mttx_depot::DeviceState::parse(&state).is_some(),
                "apple" => mttx_depot::AppleDeviceState::parse(&state).is_some(),
                _ => false,
            };
            if !parses {
                return Err(fail(format!(
                    "device {id} ({platform}) is stored as {state:?}"
                )));
            }
        }
        let actions: Vec<(String, String, String)> =
            mttx_sql::query_as("SELECT id, state, state_data FROM device_actions")
                .fetch_all(pool)
                .await
                .map_err(|error| fail(error.to_string()))?;
        for (id, state, data) in actions {
            if mttx_depot::CommandState::parse(&state).is_none() {
                return Err(fail(format!("device action {id} is stored as {state:?}")));
            }
            if !serde_json::from_str::<Value>(&data).is_ok_and(|value| value.is_object()) {
                return Err(fail(format!("device action {id} has state data {data:?}")));
            }
        }
        let commands: Vec<(String, String)> =
            mttx_sql::query_as("SELECT state, state_data FROM apple_commands")
                .fetch_all(pool)
                .await
                .map_err(|error| fail(error.to_string()))?;
        for (state, data) in commands {
            if mttx_depot::AppleCommandStatus::parse(&state).is_none() {
                return Err(fail(format!("an Apple command is stored as {state:?}")));
            }
            if !serde_json::from_str::<Value>(&data).is_ok_and(|value| value.is_object()) {
                return Err(fail(format!("an Apple command has state data {data:?}")));
            }
        }
        Ok(())
    }
}
