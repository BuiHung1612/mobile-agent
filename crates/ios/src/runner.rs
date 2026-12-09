//! The runner's identity (design D20): what its hello must name for the
//! driver to use it, and how the test manager's failures to start it read.
//! The session itself is the macOS driver's (`macos/runner.rs`).

use crate::model::RunnerSpec;

/// The version a hello's agent names after `name`, such as `0.1.0` for
/// `mobipilot-ios-runner 0.1.0`; `None` when it names another agent.
pub fn reported_version<'a>(name: &str, agent: &'a str) -> Option<&'a str> {
    agent
        .strip_prefix(name)?
        .strip_prefix(' ')
        .map(str::trim)
        .filter(|version| !version.is_empty())
}

/// Whether a hello naming `agent` is the runner `spec` asks for.
pub fn is_expected(spec: &RunnerSpec, agent: &str) -> bool {
    reported_version(&spec.name, agent) == Some(spec.version.as_str())
}

/// The launch environment variable that has the runner listen on one
/// address, the tunnel's device-side one, instead of the loopback
/// (`agent_ios::BIND_ENV`).
pub const BIND_ENV: &str = "MOBIPILOT_RUNNER_BIND";

/// The launch environment variable that names the only address the runner
/// serves, the tunnel's host-side one (`agent_ios::PEER_ENV`).
pub const PEER_ENV: &str = "MOBIPILOT_RUNNER_PEER";

/// The host's setting that leaves [`PEER_ENV`] out of the launch, for a
/// session where the runner's peer check refuses the host's own connection:
/// `MOBIPILOT_RUNNER_PEER_CHECK=off`.
pub const PEER_CHECK_ENV: &str = "MOBIPILOT_RUNNER_PEER_CHECK";

/// The first runner version that reads [`BIND_ENV`]; an older one ignores
/// it and listens on the loopback only, which the tunnel does not reach.
pub const BIND_SINCE: (u64, u64, u64) = (0, 3, 0);

/// The two ends of the CoreDevice tunnel the host opened: the device's
/// address inside it, where the runner listens when it is reached through
/// the tunnel, and the host's, the only address that may connect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TunnelEnds {
    pub device: std::net::IpAddr,
    pub host: std::net::IpAddr,
}

impl TunnelEnds {
    /// The runner's launch environment for a runner reached through this
    /// tunnel, `peer_check` leaving the host's address in or out.
    pub fn launch_env(&self, peer_check: bool) -> Vec<(&'static str, String)> {
        let mut env = vec![(BIND_ENV, self.device.to_string())];
        if peer_check {
            env.push((PEER_ENV, self.host.to_string()));
        }
        env
    }
}

/// Whether a runner of `version` reads [`BIND_ENV`]; an unreadable version
/// is not known to.
pub fn takes_bind(version: &str) -> bool {
    let core = version.split(['-', '+']).next().unwrap_or_default();
    let mut parts = core.split('.').map(str::parse::<u64>);
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(Ok(major)), Some(Ok(minor)), Some(Ok(patch)), None) => {
            (major, minor, patch) >= BIND_SINCE
        }
        _ => false,
    }
}

/// Why the test manager's session ended before the runner's hello, read
/// from what `idevice` reported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartFailure {
    /// RSD does not list the test manager: the developer disk image is not
    /// mounted ("service not found").
    NoTestManager,
    /// The test manager did not answer its handshake, which S10 saw for a
    /// minute or two after runners were ended mid-start; a later start can
    /// succeed.
    HandshakeUnanswered(String),
    /// XCTest could not load the test bundle (`XCTestErrorDomain` 103),
    /// which `idevice` 0.1.68 reports as an untrusted developer certificate
    /// though S10's cause was an executable of the wrong architecture.
    BundleNotLoaded(String),
    /// Anything else, as reported.
    Other(String),
}

impl StartFailure {
    /// Reads `reason`, the session's error as `idevice` describes it.
    pub fn classify(reason: &str) -> StartFailure {
        let lower = reason.to_ascii_lowercase();
        if lower.contains("service not found") || lower.contains("servicenotfound") {
            StartFailure::NoTestManager
        } else if lower.contains("timed out") && !lower.contains("runner") {
            StartFailure::HandshakeUnanswered(reason.to_owned())
        } else if lower.contains("untrusted developer certificate")
            || lower.contains("nserror code 103")
        {
            StartFailure::BundleNotLoaded(reason.to_owned())
        } else {
            StartFailure::Other(reason.to_owned())
        }
    }

    /// What a person reads of it.
    pub fn describe(&self) -> String {
        match self {
            StartFailure::NoTestManager => "RSD lists no com.apple.dt.testmanagerd.remote, which \
                 the developer disk image carries"
                .to_owned(),
            StartFailure::HandshakeUnanswered(reason) => format!(
                "the test manager did not answer its handshake ({reason}); it stops answering for \
                 a minute or two after a runner is ended mid-start"
            ),
            StartFailure::BundleNotLoaded(reason) => format!(
                "XCTest could not load the runner's test bundle ({reason}); idevice reports this \
                 as an untrusted certificate, but an executable not thinned to arm64 gives it too"
            ),
            StartFailure::Other(reason) => reason.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hello_names_the_runner_and_its_version() {
        let spec = RunnerSpec::new("0.1.0");
        assert_eq!(spec.agent(), "mobipilot-ios-runner 0.1.0");
        assert!(is_expected(&spec, "mobipilot-ios-runner 0.1.0"));
        assert!(!is_expected(&spec, "mobipilot-ios-runner 0.0.9"));
        assert!(!is_expected(&spec, "mobipilot-android 0.1.0"));
        assert!(!is_expected(&spec, "mobipilot-ios-runner"));
        assert_eq!(
            reported_version("mobipilot-ios-runner", "mobipilot-ios-runner 0.0.9"),
            Some("0.0.9")
        );
        assert_eq!(
            reported_version("mobipilot-ios-runner", "mobipilot-ios-runnerx 1"),
            None
        );
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn the_launch_environment_names_the_runners_variables_and_the_tunnels_two_ends() {
        // The names are the runner's own (agent-ios's `lib.rs`).
        assert_eq!(BIND_ENV, agent_ios::BIND_ENV);
        assert_eq!(PEER_ENV, agent_ios::PEER_ENV);
        let ends = TunnelEnds {
            device: "fd00:db8::1".parse().unwrap(),
            host: "fd00:db8::2".parse().unwrap(),
        };
        assert_eq!(
            ends.launch_env(true),
            vec![
                ("MOBIPILOT_RUNNER_BIND", "fd00:db8::1".to_owned()),
                ("MOBIPILOT_RUNNER_PEER", "fd00:db8::2".to_owned())
            ]
        );
        assert_eq!(ends.launch_env(false).len(), 1);
        // What the host passes is what the runner accepts.
        let plan = agent_ios::listen_plan(
            crate::model::RUNNER_PORT,
            Some(&ends.launch_env(true)[0].1),
            Some(&ends.launch_env(true)[1].1),
        )
        .expect("the runner takes the tunnel's addresses");
        assert_eq!(plan.address.ip(), ends.device);
        assert_eq!(plan.peer, Some(ends.host));
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn the_runner_built_beside_the_driver_takes_the_address_and_an_older_one_does_not() {
        assert!(takes_bind(agent_ios::VERSION));
        assert!(takes_bind("0.3.0") && takes_bind("0.10.1") && takes_bind("1.0.0-rc.1"));
        assert!(!takes_bind("0.2.2") && !takes_bind("0.2.99"));
        assert!(!takes_bind("") && !takes_bind("0.3") && !takes_bind("x.y.z"));
    }

    #[test]
    fn the_test_managers_failures_say_what_stands_in_the_way() {
        assert_eq!(
            StartFailure::classify("service not found"),
            StartFailure::NoTestManager
        );
        assert!(matches!(
            StartFailure::classify("xctest session timed out after 30.0s"),
            StartFailure::HandshakeUnanswered(_)
        ));
        assert!(matches!(
            StartFailure::classify(
                "untrusted developer certificate — go to Settings → General → VPN & Device Management"
            ),
            StartFailure::BundleNotLoaded(_)
        ));
        assert!(matches!(
            StartFailure::classify("NSError code 103"),
            StartFailure::BundleNotLoaded(_)
        ));
        assert!(matches!(
            StartFailure::classify("test runner did not connect within the timeout"),
            StartFailure::Other(_)
        ));
        assert!(
            StartFailure::BundleNotLoaded("103".into())
                .describe()
                .contains("arm64")
        );
    }
}
