/// Whether a device joins a tenant that already has `counted` devices counting
/// against `limit`. A device that already counts is always admitted.
pub fn admit(already_active: bool, counted: u32, limit: Option<u32>) -> bool {
    already_active || limit.is_none_or(|limit| counted < limit)
}

#[cfg(test)]
mod tests {
    use super::*;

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
