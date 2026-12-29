use super::device::{before_unenroll, expired};
use crate::run::trace::Answer;

use mttx_depot::CommandState;
use mttx_domain::DeviceState;

use super::*;
use super::{device::*, profiles::*};
use crate::reply::Failure;
use crate::state::Env;

impl AppleWorld {
    /// One check-in: the device sends `Idle` and answers each command it gets,
    /// the first with `answer` and the rest with `Acknowledged`, until the
    /// server has nothing more.
    pub(super) async fn apple_session(
        &mut self,
        env: &mut Env,
        replica: usize,
        tenant: usize,
        index: usize,
        answer: Answer,
    ) -> Result<(), Failure> {
        let device = env.tenants.at(tenant).devices[index].clone();
        let idle = plist_xml(vec![
            ("Status", text("Idle")),
            ("UDID", text(&device.platform.apple().udid)),
        ]);
        if device.unenrolled() {
            let reply = self
                .apple_mdm(env, replica, &device, RESULT_CONTENT_TYPE, idle)
                .await?;
            if device.platform.apple().checked_out {
                if (200..300).contains(&reply.status) {
                    return Err(Failure::new(
                        "retired-device",
                        format!(
                            "a checked-out device's certificate still works: {}",
                            reply.describe()
                        ),
                    ));
                }
                env.observe.cover("apple-checked-out-refused");
                return Ok(());
            }
            if reply.status == 200 && !reply.body.is_empty() {
                let command = parse_command(&reply.body)?;
                if device
                    .actions
                    .iter()
                    .any(|action| action.id == command.uuid)
                {
                    return Err(Failure::new(
                        "no-action-after-unenroll",
                        format!(
                            "a device that left management was sent {} ({})",
                            command.request_type, command.uuid
                        ),
                    ));
                }
            }
            env.observe.cover("apple-zombie-check-in");
            return Ok(());
        }
        if expired(&device, env.shared.now_unix()) {
            let reply = self
                .apple_mdm(env, replica, &device, RESULT_CONTENT_TYPE, idle)
                .await?;
            if reply.status == 200 {
                return Err(Failure::new(
                    "apple-certificate-expired",
                    format!(
                        "a device whose certificate expired checked in: {}",
                        reply.describe()
                    ),
                ));
            }
            env.observe.cover("apple-certificate-expired");
            return Ok(());
        }
        let mut message = idle;
        let mut answered_first = false;
        let mut first_reply = true;
        for _ in 0..SESSION_LIMIT {
            let device = env.tenants.at(tenant).devices[index].clone();
            let reply = self
                .apple_mdm(env, replica, &device, RESULT_CONTENT_TYPE, message)
                .await?;
            if reply.status != 200 {
                return Err(Failure::new(
                    "apple-check-in",
                    format!(
                        "a {:?} device's check-in returned {}",
                        device.state(),
                        reply.describe()
                    ),
                ));
            }
            if first_reply {
                first_reply = false;
                complete_syncs(&mut env.tenants.at_mut(tenant).devices[index]);
                env.observe.cover("apple-check-in");
            }
            if reply.body.is_empty() {
                return Ok(());
            }
            let command = parse_command(&reply.body)?;
            let synthetic = command.request_type == "DeclarativeManagement";
            if !synthetic && !answered_first && answer == Answer::Lost {
                env.observe.cover("apple-reply-lost");
                return Ok(());
            }
            let status = if synthetic || answered_first {
                Answer::Acknowledged
            } else {
                answered_first = true;
                answer
            };
            let action = device
                .actions
                .iter()
                .find(|action| action.id == command.uuid)
                .cloned();
            if let Some(action) = &action
                && request_type(action.kind) != Some(command.request_type.as_str())
            {
                return Err(Failure::new(
                    "apple-commands",
                    format!(
                        "action {} ({}) reached the device as {}",
                        action.id,
                        action.kind.as_str(),
                        command.request_type
                    ),
                ));
            }
            if action.is_none() && !synthetic && command.request_type != "DeviceInformation" {
                return Err(Failure::new(
                    "apple-commands",
                    format!(
                        "the device got {} ({}), which nobody asked for",
                        command.request_type, command.uuid
                    ),
                ));
            }
            let mut fields = vec![
                ("UDID", text(&device.platform.apple().udid)),
                ("CommandUUID", text(&command.uuid)),
                ("Status", text(status.status())),
            ];
            if command.request_type == "DeviceInformation" && status == Answer::Acknowledged {
                let mut queries = plist::Dictionary::new();
                queries.insert(
                    "IsSupervised".to_owned(),
                    plist::Value::Boolean(device.platform.apple().hardware_supervised),
                );
                fields.push(("QueryResponses", plist::Value::Dictionary(queries)));
            }
            if status == Answer::Error {
                let mut chain = plist::Dictionary::new();
                chain.insert("ErrorCode".to_owned(), plist::Value::Integer(12021.into()));
                chain.insert("ErrorDomain".to_owned(), text("MCMDMErrorDomain"));
                fields.push((
                    "ErrorChain",
                    plist::Value::Array(vec![plist::Value::Dictionary(chain)]),
                ));
            }
            message = plist_xml(fields);
            let stored = &mut env.tenants.at_mut(tenant).devices[index];
            match status {
                Answer::Acknowledged => {
                    let executed = stored
                        .platform
                        .apple_mut()
                        .executions
                        .entry(command.uuid.clone())
                        .or_default();
                    *executed += 1;
                    if *executed > 1 && !synthetic {
                        return Err(Failure::new(
                            "one-action-one-execution",
                            format!(
                                "the device was sent {} ({}) again after carrying it out",
                                command.request_type, command.uuid
                            ),
                        ));
                    }
                    if command.request_type == "DeviceInformation" {
                        stored.platform.apple_mut().supervised =
                            Some(device.platform.apple().hardware_supervised);
                    }
                    if !synthetic {
                        env.observe.cover("apple-command-acknowledged");
                    }
                }
                Answer::Error => {
                    env.observe.cover("apple-command-error");
                }
                Answer::NotNow => {
                    env.observe.cover("apple-not-now");
                }
                Answer::Lost => {}
            }
            let stored = &mut env.tenants.at_mut(tenant).devices[index];
            if let Some(action) = &action
                && status != Answer::NotNow
            {
                if let Some(model) = stored
                    .actions
                    .iter_mut()
                    .find(|model| model.id == action.id)
                    && model.pending()
                {
                    model.state = if status == Answer::Acknowledged {
                        CommandState::Completed
                    } else {
                        CommandState::Failed
                    };
                }
                if terminating(action.kind) {
                    if status == Answer::Acknowledged {
                        stored.set_state(DeviceState::Unenrolled);
                    } else if stored.state() == Some(DeviceState::Unenrolling) {
                        let resume = before_unenroll(&stored);
                        stored.set_state(resume);
                    }
                }
            }
            if stored.unenrolled() {
                let device = stored.clone();
                let reply = self
                    .apple_mdm(env, replica, &device, RESULT_CONTENT_TYPE, message)
                    .await?;
                expect_raw(&reply, "apple-check-in")?;
                env.observe.cover("apple-unenrolled");
                return Ok(());
            }
        }
        Ok(())
    }
}
