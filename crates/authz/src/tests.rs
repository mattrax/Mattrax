use std::collections::BTreeMap;

use grant::{AnyOf, Capability, Minter, Requirement};
use mttx_domain::audit::{AuditActor, Credential, SessionHint, SystemTask};
use mttx_domain::{
    Actor, DeviceId, DevicePlatform, Permission, PermissionSet, TenantId, Timestamp,
};

use crate::implications::IMPLICATIONS;
use crate::*;

fn permissions_from(bits: u16) -> PermissionSet {
    Permission::ALL
        .iter()
        .enumerate()
        .filter(|(index, _)| bits & (1 << (index % 16)) != 0)
        .map(|(_, permission)| *permission)
        .collect()
}

fn tenant() -> TenantId {
    TenantId::from_label("tnt-test")
}

fn actor() -> Actor {
    Actor {
        provider: "oidc:test".to_owned(),
        subject: "ada".to_owned(),
        email: None,
    }
}

fn identity() -> Identity {
    Identity::new(
        CallerIdentity {
            actor: actor(),
            claims: BTreeMap::new(),
        },
        Credential::Cookie,
        None,
        None,
    )
}

fn agrees<R: Requirement>(permissions: &PermissionSet) {
    let expected = R::check(&Held(permissions));
    match Authority::new().tenant::<R>(identity(), tenant(), permissions) {
        Ok(proof) => {
            assert!(expected.is_ok());
            assert_eq!(proof.tenant(), &tenant());
            assert_eq!(proof.principal().actor(), &actor());
        }
        Err(denied) => assert_eq!(expected, Err(denied)),
    }
}

fn names_its_permission<C: Capability + PermissionMarker>() -> bool {
    C::NAME == C::PERMISSION.name()
}

#[tear_pbt::test]
fn every_implication_holds_for_every_permission_set(bits: u16) {
    let permissions = permissions_from(bits);
    for implication in IMPLICATIONS {
        assert!(
            (implication.holds)(&permissions),
            "{} fails for {permissions:?}",
            implication.name
        );
    }
}

#[tear_pbt::test]
fn admin_accepts_exactly_the_administrators(bits: u16) {
    let permissions = permissions_from(bits);
    assert_eq!(
        Admin::check(&Held(&permissions)).is_ok(),
        mttx_domain::is_administrator(&permissions)
    );
}

#[tear_pbt::test]
fn enroll_accepts_exactly_the_sets_that_may_enroll(bits: u16) {
    let permissions = permissions_from(bits);
    assert_eq!(
        Enroll::check(&Held(&permissions)).is_ok(),
        mttx_domain::may_enroll(&permissions)
    );
}

#[tear_pbt::test]
fn a_tenant_grant_exists_exactly_when_the_requirement_holds(bits: u16) {
    let permissions = permissions_from(bits);
    agrees::<Admin>(&permissions);
    agrees::<Enroll>(&permissions);
    agrees::<SecretsWrite>(&permissions);
    agrees::<(SecretsRead, DevicesRead)>(&permissions);
    agrees::<AnyOf<(DevicesRead, AuditRead)>>(&permissions);
}

#[tear_pbt::test]
fn an_upgrade_exists_exactly_when_the_new_requirement_holds(bits: u16) {
    let permissions = permissions_from(bits);
    let base: Grant<DevicesRead> =
        Minter::new(MattraxAuthority(())).mint(identity(), Tenant { id: tenant() });
    let upgraded = Authority::new().upgrade::<Enroll, _, _>(&base, &permissions);
    assert_eq!(upgraded.is_ok(), Enroll::check(&Held(&permissions)).is_ok());
}

#[test]
fn every_marker_names_the_permission_it_stands_for() {
    assert_eq!(
        [
            names_its_permission::<DeploymentsRead>(),
            names_its_permission::<DeploymentsWrite>(),
            names_its_permission::<DeploymentsApprove>(),
            names_its_permission::<SecretsRead>(),
            names_its_permission::<SecretsWrite>(),
            names_its_permission::<DevicesRead>(),
            names_its_permission::<DevicesManage>(),
            names_its_permission::<DevicesSelfEnroll>(),
            names_its_permission::<ApnsRead>(),
            names_its_permission::<ApnsWrite>(),
            names_its_permission::<TenantsWrite>(),
            names_its_permission::<BillingManage>(),
            names_its_permission::<AuditRead>(),
        ],
        [true; 13]
    );
}

#[test]
fn a_system_grant_records_its_task_as_the_actor() {
    let proof = Authority::new().system::<Purge>(tenant());
    assert_eq!(
        proof.actor(),
        AuditActor::System {
            task: SystemTask::Purge
        }
    );
}

#[test]
fn a_device_grant_records_the_device_as_the_actor() {
    let device = DeviceId::from_label("dev-test");
    let proof = Authority::new().device(
        Device {
            device: device.clone(),
            platform: DevicePlatform::Apple,
            origin: None,
        },
        tenant(),
    );
    assert_eq!(
        proof.actor(),
        AuditActor::Device {
            device,
            platform: DevicePlatform::Apple,
        }
    );
}

#[test]
fn an_identity_grant_records_the_hint_of_its_session() {
    let session = SessionRef {
        key: Some(SessionKey("0123456789abcdef".to_owned())),
        claims_checked_at: Timestamp::from_unix_timestamp(0).expect("in range"),
    };
    let caller = Identity::new(
        CallerIdentity {
            actor: actor(),
            claims: BTreeMap::new(),
        },
        Credential::Dpop,
        Some(session),
        None,
    );
    let permissions: PermissionSet = [Permission::SecretsRead].into_iter().collect();
    let proof = Authority::new()
        .tenant::<SecretsRead>(caller, tenant(), &permissions)
        .expect("holds secrets:read");
    assert_eq!(
        proof.actor(),
        AuditActor::identity(
            &actor(),
            Credential::Dpop,
            Some(SessionHint::from_session_hash("0123456789abcdef")),
        )
    );
}
