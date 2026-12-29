use std::collections::BTreeMap;

use grant::{AnyOf, Capability, Minter, Requirement};
use mttx_domain::audit::{AuditActor, AuditData, Credential, Outcome, SessionHint, SystemTask};
use mttx_domain::{
    Actor, AuditEventId, DeviceId, DevicePlatform, Permission, PermissionSet, SecretName, TenantId,
    Timestamp,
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
            assert_eq!(proof.principal().permissions(), permissions);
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
    let base: Grant<DevicesRead> = Minter::new(MattraxAuthority(())).mint(
        identity().with_permissions(permissions.clone()),
        Tenant { id: tenant() },
    );
    let upgraded = Authority::new().upgrade::<Enroll, _, _>(&base);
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

#[test]
fn an_audit_event_takes_its_tenant_actor_and_origin_from_each_principal() {
    let id = AuditEventId::from_label("aud-test");
    let at = Timestamp::from_unix_timestamp(0).expect("in range");
    let data = AuditData::SecretDeleted {
        name: SecretName::parse("db-password").expect("valid name"),
    };
    let permissions: PermissionSet = [Permission::SecretsWrite].into_iter().collect();
    let identity_grant = Authority::new()
        .tenant::<SecretsWrite>(identity(), tenant(), &permissions)
        .expect("holds secrets:write");
    let device = DeviceId::from_label("dev-test");
    let device_grant = Authority::new().device(
        Device {
            device: device.clone(),
            platform: DevicePlatform::Apple,
            origin: None,
        },
        tenant(),
    );
    let system_grant = Authority::new().system::<Purge>(tenant());

    let from_identity = audit_event(
        &identity_grant,
        id.clone(),
        at,
        Outcome::Success,
        data.clone(),
    );
    assert_eq!(from_identity.tenant, tenant());
    assert_eq!(
        from_identity.actor,
        AuditActor::identity(&actor(), Credential::Cookie, None)
    );
    assert_eq!(from_identity.id, id);
    assert_eq!(from_identity.at, at);
    assert_eq!(from_identity.outcome, Outcome::Success);
    assert_eq!(from_identity.data, data);

    let from_device = audit_event(
        &device_grant,
        id.clone(),
        at,
        Outcome::Success,
        data.clone(),
    );
    assert_eq!(from_device.tenant, tenant());
    assert_eq!(
        from_device.actor,
        AuditActor::Device {
            device,
            platform: DevicePlatform::Apple,
        }
    );

    let from_system = audit_event(&system_grant, id, at, Outcome::Success, data);
    assert_eq!(from_system.tenant, tenant());
    assert_eq!(
        from_system.actor,
        AuditActor::System {
            task: SystemTask::Purge
        }
    );
    assert_eq!(from_system.origin, None);
}
