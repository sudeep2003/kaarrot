use toml::Value;

use crate::error::MigrationErrorReason;
use crate::ConfigError;

pub(crate) type MigrationStep = fn(&mut Value) -> Result<(), ConfigError>;

pub(crate) const STEPS: &[MigrationStep] = &[
    migrate_v0_to_v1,
    migrate_v1_to_v2,
    migrate_v2_to_v3,
    migrate_v3_to_v4,
    migrate_v4_to_v5,
    migrate_v5_to_v6,
    migrate_v6_to_v7,
    migrate_v7_to_v8,
    migrate_v8_to_v9,
    migrate_v9_to_v10,
    migrate_v10_to_v11,
    migrate_v11_to_v12,
    migrate_v12_to_v13,
    migrate_v13_to_v14,
    migrate_v14_to_v15,
    migrate_v15_to_v16,
    migrate_v16_to_v17,
    migrate_v17_to_v18,
    migrate_v18_to_v19,
    migrate_v19_to_v20,
    migrate_v20_to_v21,
    migrate_v21_to_v22,
    migrate_v22_to_v23,
];

fn migrate_v0_to_v1(value: &mut Value) -> Result<(), ConfigError> {
    set_version(value, 1)
}

fn migrate_v1_to_v2(value: &mut Value) -> Result<(), ConfigError> {
    set_version(value, 2)
}

fn migrate_v2_to_v3(value: &mut Value) -> Result<(), ConfigError> {
    if let Some(services) = value
        .as_table_mut()
        .and_then(|t| t.get_mut("services"))
        .and_then(Value::as_table_mut)
    {
        if let Some(Value::Array(enabled)) = services.remove("enabled") {
            for entry in enabled {
                if let Value::String(name) = entry {
                    let mut inst = toml::value::Table::new();
                    inst.insert("enabled".to_string(), Value::Boolean(true));
                    services.insert(name, Value::Table(inst));
                }
            }
        }
    }
    set_version(value, 3)
}

fn migrate_v3_to_v4(value: &mut Value) -> Result<(), ConfigError> {
    set_version(value, 4)
}

fn migrate_v4_to_v5(value: &mut Value) -> Result<(), ConfigError> {
    set_version(value, 5)
}

fn migrate_v5_to_v6(value: &mut Value) -> Result<(), ConfigError> {
    set_version(value, 6)
}

fn migrate_v6_to_v7(value: &mut Value) -> Result<(), ConfigError> {
    set_version(value, 7)
}

fn migrate_v7_to_v8(value: &mut Value) -> Result<(), ConfigError> {
    set_version(value, 8)
}

fn migrate_v8_to_v9(value: &mut Value) -> Result<(), ConfigError> {
    set_version(value, 9)
}

fn migrate_v9_to_v10(value: &mut Value) -> Result<(), ConfigError> {
    set_version(value, 10)
}

fn migrate_v10_to_v11(value: &mut Value) -> Result<(), ConfigError> {
    set_version(value, 11)
}

fn migrate_v11_to_v12(value: &mut Value) -> Result<(), ConfigError> {
    set_version(value, 12)
}

fn migrate_v12_to_v13(value: &mut Value) -> Result<(), ConfigError> {
    set_version(value, 13)
}

fn migrate_v13_to_v14(value: &mut Value) -> Result<(), ConfigError> {
    set_version(value, 14)
}

fn migrate_v14_to_v15(value: &mut Value) -> Result<(), ConfigError> {
    if let Some(services) = value.get_mut("services").and_then(Value::as_table_mut) {
        for (key, inst) in services.iter_mut() {
            if !key.contains(':') {
                if let Some(table) = inst.as_table_mut() {
                    table.insert("enabled".to_string(), Value::Boolean(true));
                }
            }
        }
    }
    set_version(value, 15)
}

fn migrate_v15_to_v16(value: &mut Value) -> Result<(), ConfigError> {
    set_version(value, 16)
}

fn migrate_v16_to_v17(value: &mut Value) -> Result<(), ConfigError> {
    set_version(value, 17)
}

fn migrate_v17_to_v18(value: &mut Value) -> Result<(), ConfigError> {
    set_version(value, 18)
}

fn migrate_v18_to_v19(value: &mut Value) -> Result<(), ConfigError> {
    set_version(value, 19)
}

fn migrate_v19_to_v20(value: &mut Value) -> Result<(), ConfigError> {
    set_version(value, 20)
}

fn migrate_v20_to_v21(value: &mut Value) -> Result<(), ConfigError> {
    set_version(value, 21)
}

fn migrate_v21_to_v22(value: &mut Value) -> Result<(), ConfigError> {
    set_version(value, 22)
}

fn migrate_v22_to_v23(value: &mut Value) -> Result<(), ConfigError> {
    set_version(value, 23)
}

fn set_version(value: &mut Value, n: i64) -> Result<(), ConfigError> {
    let table = value.as_table_mut().ok_or(ConfigError::Migration {
        reason: MigrationErrorReason::MissingVersion,
    })?;
    table.insert("version".to_string(), Value::Integer(n));
    Ok(())
}

pub(crate) fn read_version(value: &Value) -> Result<u32, ConfigError> {
    let table = value.as_table().ok_or(ConfigError::Migration {
        reason: MigrationErrorReason::MissingVersion,
    })?;
    let v = table.get("version").ok_or(ConfigError::Migration {
        reason: MigrationErrorReason::MissingVersion,
    })?;
    let n = v.as_integer().ok_or(ConfigError::Migration {
        reason: MigrationErrorReason::NonIntegerVersion,
    })?;
    u32::try_from(n).map_err(|_| ConfigError::Migration {
        reason: MigrationErrorReason::NonIntegerVersion,
    })
}

pub(crate) fn up(value: &mut Value, found: u32) -> Result<(), ConfigError> {
    let mut current = found;
    while current < crate::CURRENT_VERSION {
        let idx = usize::try_from(current).map_err(|_| ConfigError::Migration {
            reason: MigrationErrorReason::MissingStep { from: current },
        })?;
        let step = STEPS.get(idx).ok_or(ConfigError::Migration {
            reason: MigrationErrorReason::MissingStep { from: current },
        })?;
        step(value)?;
        current = current.checked_add(1).ok_or(ConfigError::Migration {
            reason: MigrationErrorReason::MissingStep { from: current },
        })?;
    }
    Ok(())
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use toml::Value;

    use super::*;

    #[test]
    fn steps_cover_every_version_below_current() {
        assert_eq!(STEPS.len(), crate::CURRENT_VERSION as usize);
    }

    #[test]
    fn current_version_pinned() {
        assert_eq!(crate::CURRENT_VERSION, 23);
    }

    #[test]
    fn v16_to_v17_is_a_bare_version_bump() {
        let mut v: Value = toml::from_str("version = 16\n").unwrap();
        migrate_v16_to_v17(&mut v).unwrap();
        assert_eq!(read_version(&v).unwrap(), 17);
    }

    #[test]
    fn v17_to_v18_is_a_bare_version_bump() {
        let mut v: Value = toml::from_str("version = 17\n").unwrap();
        migrate_v17_to_v18(&mut v).unwrap();
        assert_eq!(read_version(&v).unwrap(), 18);
    }

    #[test]
    fn v18_to_v19_is_a_bare_version_bump() {
        let mut v: Value = toml::from_str("version = 18\n").unwrap();
        migrate_v18_to_v19(&mut v).unwrap();
        assert_eq!(read_version(&v).unwrap(), 19);
    }

    #[test]
    fn v19_to_v20_is_a_bare_version_bump() {
        let mut v: Value = toml::from_str("version = 19\n").unwrap();
        migrate_v19_to_v20(&mut v).unwrap();
        assert_eq!(read_version(&v).unwrap(), 20);
    }

    #[test]
    fn v20_to_v21_is_a_bare_version_bump() {
        let mut v: Value = toml::from_str("version = 20\n").unwrap();
        migrate_v20_to_v21(&mut v).unwrap();
        assert_eq!(read_version(&v).unwrap(), 21);
    }

    #[test]
    fn v21_to_v22_is_a_bare_version_bump() {
        let mut v: Value = toml::from_str("version = 21\n").unwrap();
        migrate_v21_to_v22(&mut v).unwrap();
        assert_eq!(read_version(&v).unwrap(), 22);
    }

    #[test]
    fn v22_to_v23_is_a_bare_version_bump() {
        let mut v: Value = toml::from_str("version = 22\n").unwrap();
        migrate_v22_to_v23(&mut v).unwrap();
        assert_eq!(read_version(&v).unwrap(), 23);
    }

    #[test]
    fn v13_to_v14_is_a_bare_version_bump() {
        let mut v: Value = toml::from_str("version = 13\n").unwrap();
        migrate_v13_to_v14(&mut v).unwrap();
        assert_eq!(read_version(&v).unwrap(), 14);
    }

    #[test]
    fn v15_to_v16_is_a_bare_version_bump() {
        let mut v: Value = toml::from_str("version = 15\n").unwrap();
        migrate_v15_to_v16(&mut v).unwrap();
        assert_eq!(read_version(&v).unwrap(), 16);
    }

    #[test]
    fn v3_to_v4_is_a_bare_version_bump() {
        let mut v: Value = toml::from_str("version = 3\n").unwrap();
        migrate_v3_to_v4(&mut v).unwrap();
        assert_eq!(read_version(&v).unwrap(), 4);
    }

    #[test]
    fn v4_to_v5_is_a_bare_version_bump() {
        let mut v: Value = toml::from_str("version = 4\n").unwrap();
        migrate_v4_to_v5(&mut v).unwrap();
        assert_eq!(read_version(&v).unwrap(), 5);
    }

    #[test]
    fn v5_to_v6_is_a_bare_version_bump() {
        let mut v: Value = toml::from_str("version = 5\n").unwrap();
        migrate_v5_to_v6(&mut v).unwrap();
        assert_eq!(read_version(&v).unwrap(), 6);
    }

    #[test]
    fn v6_to_v7_is_a_bare_version_bump() {
        let mut v: Value = toml::from_str("version = 6\n").unwrap();
        migrate_v6_to_v7(&mut v).unwrap();
        assert_eq!(read_version(&v).unwrap(), 7);
    }

    #[test]
    fn v8_to_v9_is_a_bare_version_bump() {
        let mut v: Value = toml::from_str("version = 8\n").unwrap();
        migrate_v8_to_v9(&mut v).unwrap();
        assert_eq!(read_version(&v).unwrap(), 9);
    }

    #[test]
    fn v9_to_v10_is_a_bare_version_bump() {
        let mut v: Value = toml::from_str("version = 9\n").unwrap();
        migrate_v9_to_v10(&mut v).unwrap();
        assert_eq!(read_version(&v).unwrap(), 10);
    }

    #[test]
    fn v10_to_v11_is_a_bare_version_bump() {
        let mut v: Value = toml::from_str("version = 10\n").unwrap();
        migrate_v10_to_v11(&mut v).unwrap();
        assert_eq!(read_version(&v).unwrap(), 11);
    }

    #[test]
    fn v11_to_v12_is_a_bare_version_bump() {
        let mut v: Value = toml::from_str("version = 11\n").unwrap();
        migrate_v11_to_v12(&mut v).unwrap();
        assert_eq!(read_version(&v).unwrap(), 12);
    }

    #[test]
    fn v12_to_v13_is_a_bare_version_bump() {
        let mut v: Value = toml::from_str("version = 12\n").unwrap();
        migrate_v12_to_v13(&mut v).unwrap();
        assert_eq!(read_version(&v).unwrap(), 13);
    }

    #[test]
    fn v14_to_v15_bumps_version_with_no_services_section() {
        let mut v: Value = toml::from_str("version = 14\n").unwrap();
        migrate_v14_to_v15(&mut v).unwrap();
        assert_eq!(read_version(&v).unwrap(), 15);
    }

    #[test]
    fn v14_to_v15_enables_existing_single_instance_engines() {
        let mut v: Value = toml::from_str(
            "version = 14\n[services.redis]\nenabled = false\n[services.mysql]\nversion = \"8.4\"\n",
        )
        .unwrap();
        migrate_v14_to_v15(&mut v).unwrap();
        assert_eq!(read_version(&v).unwrap(), 15);
        assert_eq!(v["services"]["redis"]["enabled"].as_bool(), Some(true));
        assert_eq!(v["services"]["mysql"]["enabled"].as_bool(), Some(true));
    }

    #[test]
    fn v2_to_v3_rewrites_enabled_array_into_service_tables() {
        let mut v: Value =
            toml::from_str("version = 2\n[services]\nenabled = [\"redis\", \"mysql\"]\n").unwrap();
        migrate_v2_to_v3(&mut v).unwrap();
        assert_eq!(read_version(&v).unwrap(), 3);
        let services = v.get("services").and_then(Value::as_table).unwrap();
        assert!(
            services.get("enabled").is_none(),
            "enabled array must be removed"
        );
        for name in ["redis", "mysql"] {
            let inst = services.get(name).and_then(Value::as_table).unwrap();
            assert_eq!(inst.get("enabled"), Some(&Value::Boolean(true)));
        }
    }

    #[test]
    fn read_version_accepts_canonical() {
        let v: Value = toml::from_str("version = 1").unwrap();
        assert_eq!(read_version(&v).unwrap(), 1);
    }

    #[test]
    fn read_version_rejects_missing_key() {
        let v: Value = toml::from_str("tld = \"test\"").unwrap();
        match read_version(&v) {
            Err(ConfigError::Migration {
                reason: MigrationErrorReason::MissingVersion,
            }) => {}
            other => panic!("expected MissingVersion, got {other:?}"),
        }
    }

    #[test]
    fn read_version_rejects_non_integer() {
        let v: Value = toml::from_str("version = \"1\"").unwrap();
        match read_version(&v) {
            Err(ConfigError::Migration {
                reason: MigrationErrorReason::NonIntegerVersion,
            }) => {}
            other => panic!("expected NonIntegerVersion, got {other:?}"),
        }
    }

    #[test]
    fn read_version_rejects_negative() {
        let v: Value = toml::from_str("version = -1").unwrap();
        match read_version(&v) {
            Err(ConfigError::Migration {
                reason: MigrationErrorReason::NonIntegerVersion,
            }) => {}
            other => panic!("expected NonIntegerVersion for negative, got {other:?}"),
        }
    }

    #[test]
    fn read_version_rejects_non_table_root_via_constructed_value() {
        let v = Value::Integer(42);
        match read_version(&v) {
            Err(ConfigError::Migration {
                reason: MigrationErrorReason::MissingVersion,
            }) => {}
            other => panic!("expected MissingVersion via non-table branch, got {other:?}"),
        }
    }

    #[test]
    fn up_migrates_v1_to_current_via_steps_index_one() {
        let mut v: Value = toml::from_str("version = 1").unwrap();
        up(&mut v, 1).unwrap();
        assert_eq!(read_version(&v).unwrap(), crate::CURRENT_VERSION);
    }

    #[test]
    fn up_walks_v0_all_the_way_to_current() {
        let mut v: Value = toml::from_str("version = 0").unwrap();
        up(&mut v, 0).unwrap();
        assert_eq!(read_version(&v).unwrap(), crate::CURRENT_VERSION);
    }
}
