/// Whether a device may join a tenant under its limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Admission {
    Admitted,
    /// The tenant's `max_devices` from its configuration is reached.
    DeviceLimit,
    /// The enrollment limit from Cloud Services is reached.
    EnrollmentLimit,
}

/// Decides whether a device joins a tenant that already has `counted` devices
/// counting against its limits. A device that already counts is always admitted.
pub fn admit(
    already_active: bool,
    counted: u32,
    max_devices: Option<u32>,
    enrollment_limit: Option<u32>,
) -> Admission {
    if already_active {
        return Admission::Admitted;
    }
    if max_devices.is_some_and(|max| counted >= max) {
        return Admission::DeviceLimit;
    }
    if enrollment_limit.is_some_and(|limit| counted >= limit) {
        return Admission::EnrollmentLimit;
    }
    Admission::Admitted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tear_pbt::test]
    fn the_enrollment_limit_admits_exactly_while_other_devices_are_below_it(
        already_active: bool,
        counted: u8,
        limit: Option<u8>,
    ) {
        let counted = u32::from(counted);
        let limit = limit.map(u32::from);
        let admitted = admit(already_active, counted, None, limit) == Admission::Admitted;
        assert_eq!(
            admitted,
            limit.is_none_or(|limit| counted < limit) || already_active
        );
    }

    #[tear_pbt::test]
    fn a_refusal_names_a_limit_that_is_reached(
        counted: u8,
        max_devices: Option<u8>,
        limit: Option<u8>,
    ) {
        let counted = u32::from(counted);
        let max_devices = max_devices.map(u32::from);
        let limit = limit.map(u32::from);
        match admit(false, counted, max_devices, limit) {
            Admission::Admitted => {
                assert!(max_devices.is_none_or(|max| counted < max));
                assert!(limit.is_none_or(|limit| counted < limit));
            }
            Admission::DeviceLimit => assert!(max_devices.is_some_and(|max| counted >= max)),
            Admission::EnrollmentLimit => {
                assert!(limit.is_some_and(|limit| counted >= limit));
                assert!(max_devices.is_none_or(|max| counted < max));
            }
        }
    }
}
