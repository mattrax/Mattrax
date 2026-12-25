/// The tighter of two device limits, where `None` means no limit.
pub fn tightest(a: Option<u32>, b: Option<u32>) -> Option<u32> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// Whether a device joins a tenant that already has `counted` devices counting
/// against `limit`. A device that already counts is always admitted.
pub fn admit(already_active: bool, counted: u32, limit: Option<u32>) -> bool {
    already_active || limit.is_none_or(|limit| counted < limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tear_pbt::test]
    fn the_tightest_limit_admits_exactly_when_both_limits_admit(
        already_active: bool,
        counted: u8,
        a: Option<u8>,
        b: Option<u8>,
    ) {
        let counted = u32::from(counted);
        let (a, b) = (a.map(u32::from), b.map(u32::from));
        assert_eq!(
            admit(already_active, counted, tightest(a, b)),
            admit(already_active, counted, a) && admit(already_active, counted, b)
        );
    }

    #[tear_pbt::test]
    fn a_new_device_is_admitted_exactly_while_other_devices_are_below_the_limit(
        counted: u8,
        limit: Option<u8>,
    ) {
        let counted = u32::from(counted);
        let limit = limit.map(u32::from);
        assert_eq!(
            admit(false, counted, limit),
            limit.is_none_or(|limit| counted < limit)
        );
        assert!(admit(true, counted, limit));
    }
}
