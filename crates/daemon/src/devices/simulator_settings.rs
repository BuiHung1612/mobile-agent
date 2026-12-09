//! Simulator-only preferences, applied before reading or launching an app.

use super::super::driver::DriverError;

const SETTINGS: [(&str, &str, bool); 2] = [
    ("com.apple.Accessibility", "ReduceMotionEnabled", true),
    ("com.apple.WebUI", "AutoFillPasswords", false),
];

pub(super) fn apply(
    skipped: bool,
    mut defaults: impl FnMut(&[&str]) -> Result<String, DriverError>,
) -> Result<&'static str, DriverError> {
    if skipped {
        return Ok("skipped (MOBIPILOT_SIMULATOR_PREFS=0)");
    }
    for (domain, key, enabled) in SETTINGS {
        let expected = if enabled { "1" } else { "0" };
        if defaults(&["read", domain, key])
            .ok()
            .as_deref()
            .map(str::trim)
            == Some(expected)
        {
            continue;
        }
        defaults(&[
            "write",
            domain,
            key,
            "-bool",
            if enabled { "true" } else { "false" },
        ])?;
        let actual = defaults(&["read", domain, key])?;
        if actual.trim() != expected {
            return Err(DriverError::new(
                "simulator_preferences",
                format!("{domain}.{key} did not read back as {expected}"),
            ));
        }
    }
    Ok("applied: Reduce Motion on, password AutoFill off (preferences verified)")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn fake_defaults_are_verified_idempotent_and_skippable() {
        let mut stored = HashMap::new();
        let mut writes = 0;
        let mut run = |args: &[&str]| {
            let key = (args[1].to_owned(), args[2].to_owned());
            if args[0] == "write" {
                stored.insert(key, if args[4] == "true" { "1" } else { "0" }.to_owned());
                writes += 1;
                Ok(String::new())
            } else {
                stored
                    .get(&key)
                    .cloned()
                    .ok_or_else(|| DriverError::new("missing", "unset"))
            }
        };
        assert!(apply(false, &mut run).unwrap().starts_with("applied"));
        assert!(apply(false, &mut run).unwrap().starts_with("applied"));
        assert_eq!(writes, 2);
        assert_eq!(
            stored[&(
                "com.apple.Accessibility".into(),
                "ReduceMotionEnabled".into()
            )],
            "1"
        );
        assert_eq!(
            stored[&("com.apple.WebUI".into(), "AutoFillPasswords".into())],
            "0"
        );
        assert!(
            apply(true, |_| panic!("skip must not call defaults"))
                .unwrap()
                .starts_with("skipped")
        );
    }

    #[test]
    fn a_failed_write_or_readback_is_not_reported_as_applied() {
        assert!(
            apply(false, |_| Err(DriverError::new(
                "failed",
                "defaults failed"
            )))
            .is_err()
        );
        assert!(apply(false, |_| Ok("0".into())).is_err());
    }
}
