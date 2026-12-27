use crate::lifecycle::CommandState;

#[test]
fn migration_check_lists_match_stored_states() {
    use std::collections::BTreeSet;
    let sqlite = include_str!("../../../depot-sqlite/migrations/0001_init.sql");
    let mysql = include_str!("../../../depot-mysql/migrations/0001_init.sql");
    for migration in [sqlite, mysql] {
        let mut lists = Vec::new();
        let mut rest = migration;
        while let Some(index) = rest.find("state IN (") {
            rest = &rest[index + "state IN (".len()..];
            if let Some(end) = rest.find(')') {
                let list: BTreeSet<String> = rest[..end]
                    .split(',')
                    .map(|value| value.trim().trim_matches(char::from(39)).to_owned())
                    .collect();
                lists.push(list);
                rest = &rest[end..];
            }
        }
        assert!(
            crate::AppleDeviceState::STORED
                .iter()
                .all(|value| crate::DeviceState::STORED.contains(value))
        );
        let expected = [
            crate::DeviceState::STORED,
            CommandState::STORED,
            crate::AppleCommandStatus::STORED,
        ];
        for values in expected {
            let values: BTreeSet<String> = values.iter().map(|value| (*value).to_owned()).collect();
            assert!(
                lists.contains(&values),
                "missing CHECK list {values:?} in {lists:?}"
            );
        }
    }
}
