//! Simulator-only preferences, applied before reading or launching an app.

use super::super::driver::DriverError;

const SETTINGS: [(&str, &str, bool); 2] = [
    ("com.apple.Accessibility", "ReduceMotionEnabled", true),
    ("com.apple.WebUI", "AutoFillPasswords", false),
];

/// Reads each setting and writes the ones that differ, verified by a
/// read-back. The settings are independent and each `defaults` call is a
/// `simctl spawn`, about 300 ms, so they run side by side.
pub(super) fn apply(
    skipped: bool,
    defaults: impl Fn(&[&str]) -> Result<String, DriverError> + Sync,
) -> Result<&'static str, DriverError> {
    if skipped {
        return Ok("skipped (MOBIPILOT_SIMULATOR_PREFS=0)");
    }
    let defaults = &defaults;
    std::thread::scope(|scope| {
        let each: Vec<_> = SETTINGS
            .iter()
            .map(|&setting| scope.spawn(move || ensure(setting, defaults)))
            .collect();
        for handle in each {
            handle.join().unwrap_or_else(|_| {
                Err(DriverError::new(
                    "simulator_preferences",
                    "a preference check panicked",
                ))
            })?;
        }
        Ok(())
    })?;
    Ok("applied: Reduce Motion on, password AutoFill off (preferences verified)")
}

fn ensure(
    (domain, key, enabled): (&str, &str, bool),
    defaults: &impl Fn(&[&str]) -> Result<String, DriverError>,
) -> Result<(), DriverError> {
    let expected = if enabled { "1" } else { "0" };
    if defaults(&["read", domain, key])
        .ok()
        .as_deref()
        .map(str::trim)
        == Some(expected)
    {
        return Ok(());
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
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[test]
    fn fake_defaults_are_verified_idempotent_and_skippable() {
        let stored = Mutex::new(HashMap::new());
        let writes = Mutex::new(0);
        let run = |args: &[&str]| {
            let key = (args[1].to_owned(), args[2].to_owned());
            let mut stored = stored.lock().unwrap();
            if args[0] == "write" {
                stored.insert(key, if args[4] == "true" { "1" } else { "0" }.to_owned());
                *writes.lock().unwrap() += 1;
                Ok(String::new())
            } else {
                stored
                    .get(&key)
                    .cloned()
                    .ok_or_else(|| DriverError::new("missing", "unset"))
            }
        };
        assert!(apply(false, run).unwrap().starts_with("applied"));
        assert!(apply(false, run).unwrap().starts_with("applied"));
        assert_eq!(*writes.lock().unwrap(), 2);
        let stored = stored.into_inner().unwrap();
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
