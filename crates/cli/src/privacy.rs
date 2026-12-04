use crate::{
    Settings,
    args::PermissionArgs,
    client::{Failure, Reply},
    code::INVALID_ARGUMENT,
};

// Services supported by this workflow; unsupported services are never passed through.
const SERVICES: &[&str] = &[
    "all",
    "calendar",
    "contacts-limited",
    "contacts",
    "location",
    "location-always",
    "photos-add",
    "photos",
    "media-library",
    "microphone",
    "motion",
    "reminders",
    "siri",
];

fn arguments<'a>(
    args: &'a PermissionArgs,
    device: Option<&'a str>,
    platform: Option<&str>,
) -> Result<Vec<&'a str>, Failure> {
    let device = device.filter(|id| id.len() == 36 && id.chars().enumerate().all(|(i,c)| if [8,13,18,23].contains(&i) { c == '-' } else { c.is_ascii_hexdigit() }))
        .ok_or_else(|| Failure::new(INVALID_ARGUMENT, "permission requires --device with an explicit iOS Simulator UDID; 'booted' and device names are not accepted"))?;
    if platform.is_some_and(|p| !p.eq_ignore_ascii_case("ios")) || !cfg!(target_os = "macos") {
        return Err(Failure::new(
            INVALID_ARGUMENT,
            "permission supports iOS Simulators on macOS only",
        ));
    }
    if !SERVICES.contains(&args.service.as_str())
        || !["grant", "reset"].contains(&args.operation.as_str())
    {
        return Err(Failure::new(
            INVALID_ARGUMENT,
            format!(
                "unsupported privacy action/service; use grant or reset and one of {}",
                SERVICES.join(", ")
            ),
        ));
    }
    if args.app.is_empty()
        || args.app.starts_with('-')
        || !args
            .app
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    {
        return Err(Failure::new(
            INVALID_ARGUMENT,
            "permission requires an app bundle identifier; reset is always scoped to that app",
        ));
    }
    Ok(vec![
        "simctl",
        "privacy",
        device,
        &args.operation,
        &args.service,
        &args.app,
    ])
}

pub(crate) fn run(args: &PermissionArgs, settings: &Settings) -> Reply {
    let argv = match arguments(
        args,
        settings.device.as_deref(),
        settings.platform.as_deref(),
    ) {
        Ok(argv) => argv,
        Err(error) => return Reply::failed(error),
    };
    match std::process::Command::new("xcrun").args(argv).output() {
        Ok(output) if output.status.success() => Reply {
            success: true,
            data: serde_json::json!({"permission": args.service, "operation": args.operation, "app": args.app, "device": settings.device}),
            error: None,
            code: None,
            warning: Some(
                "simctl privacy may terminate the app; relaunch it before continuing".into(),
            ),
        },
        Ok(output) => Reply::failed(Failure::new(
            "permission_failed",
            format!(
                "simctl privacy failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        )),
        Err(error) => Reply::failed(Failure::new(
            "permission_failed",
            format!("cannot run xcrun simctl privacy: {error}"),
        )),
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    const DEVICE: &str = "0734CB38-E924-4005-AB05-E6F69E1266C1";
    #[test]
    fn privacy_is_explicitly_scoped_and_cannot_inject_shell_arguments() {
        let mut args = PermissionArgs {
            operation: "reset".into(),
            service: "photos".into(),
            app: "dev.example.app".into(),
        };
        assert_eq!(
            arguments(&args, Some(DEVICE), Some("ios")).unwrap(),
            [
                "simctl",
                "privacy",
                DEVICE,
                "reset",
                "photos",
                "dev.example.app"
            ]
        );
        assert!(arguments(&args, Some("booted"), None).is_err());
        assert!(arguments(&args, Some(DEVICE), Some("iOS")).is_ok());
        assert!(arguments(&args, Some(DEVICE), Some("android")).is_err());
        args.app = "--help".into();
        assert!(arguments(&args, Some(DEVICE), None).is_err());
        args.app = "dev.example; echo secret".into();
        assert!(arguments(&args, Some(DEVICE), None).is_err());
        args.app = "dev.example.app".into();
        args.service = "notifications".into();
        assert!(arguments(&args, Some(DEVICE), None).is_err());
    }
}
