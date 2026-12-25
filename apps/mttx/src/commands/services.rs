//! `mttx services status`: the server's connection to Mattrax Cloud Services and the
//! configuration's tenant's enrollment limit.

use mttx_api::{ServicesState, TenantServices};

use super::{Action, Command, no_args, with_tenant};
use crate::error::Error;

pub const COMMAND: Command = Command {
    name: "services",
    about: "Show how the server and tenant use Mattrax Cloud Services",
    actions: &[STATUS],
    run: None,
};

const STATUS: Action = Action {
    name: "status",
    about: "Show the connection to Mattrax Cloud Services, the server key and the enrollment limit",
    usage: "mttx services status",
    run: status,
};

fn status(parser: &mut lexopt::Parser, action: &'static Action) -> Result<(), Error> {
    if !no_args(parser, action)? {
        return Ok(());
    }
    with_tenant(async |client, tenant| {
        let health = client
            .health()
            .await
            .map_err(|error| crate::error::client(error.into_error()))?;
        let view = client
            .get_tenant(tenant)
            .await
            .map_err(crate::error::client)?;
        println!("Cloud Services: {}", state_name(health.services.state));
        if let Some(key_id) = &health.services.key_id {
            println!("Server key: {key_id}");
            if health.services.hosted {
                println!("Hosted: yes");
            } else if health.services.claimed {
                println!("Claimed: yes");
            } else {
                println!(
                    "Claimed: no (the claim URL is in the server's logs; open it while signed in to your Mattrax account)"
                );
            }
        }
        print_tenant_services(&view.services);
        Ok::<(), Error>(())
    })
}

pub(crate) fn state_name(state: ServicesState) -> &'static str {
    match state {
        ServicesState::Off => "off",
        ServicesState::Connected => "connected",
        ServicesState::Disconnected => "disconnected",
    }
}

pub(crate) fn print_tenant_services(services: &TenantServices) {
    match services.enrollment_limit {
        Some(limit) => {
            println!(
                "Enrollment limit: {} of {limit} devices",
                services.active_devices
            );
            if services.active_devices >= limit {
                println!(
                    "New devices can't enroll until the tenant subscribes on Mattrax Cloud Services."
                );
            }
        }
        None => println!(
            "Enrollment limit: none ({} active devices)",
            services.active_devices
        ),
    }
}
