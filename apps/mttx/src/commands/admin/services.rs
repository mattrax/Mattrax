//! `mttx services status`: the server's connection to Mattrax Cloud Services and the
//! device allowance of the configuration's tenant.

use mttx_api::{ServicesState, TenantPath, TenantServices};

use crate::commands::{Kind, Node, no_args, with_tenant};
use crate::error::Error;

pub const COMMAND: Node = Node {
    name: "services",
    about: "Show how the server and tenant use Mattrax Cloud Services",
    usage: "mttx services <action>",
    kind: Kind::Group {
        children: &[STATUS],
        default: None,
    },
};

const STATUS: Node = Node {
    name: "status",
    about: "Show the connection to Mattrax Cloud Services, the server key and the tenant's device allowance",
    usage: "mttx services status",
    kind: Kind::Leaf(status),
};

fn status(parser: &mut lexopt::Parser, action: &'static Node) -> Result<(), Error> {
    if !no_args(parser, action)? {
        return Ok(());
    }
    with_tenant(async |client, tenant| {
        let health = client
            .health()
            .await
            .map_err(|error| crate::error::client(mttx_client::Error::from(error)))?;
        let view = client
            .get_tenant(TenantPath {
                tenant: tenant.clone(),
            })
            .await
            .map_err(crate::error::client)?;
        println!("Cloud Services: {}", state_name(health.services.state));
        if let Some(key_id) = &health.services.key_id {
            println!("Server key: {key_id}");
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
    println!("Active devices: {}", services.active_devices);
    let Some(allowance) = &services.allowance else {
        return;
    };
    match allowance.allowed_devices {
        Some(allowed) => println!(
            "Free devices: {} of {allowed}. Subscribe on Mattrax Cloud Services to enroll more.",
            services.active_devices.min(allowed)
        ),
        None => println!(
            "Subscribed on Mattrax Cloud Services until at least {}",
            allowance.valid_until
        ),
    }
}
