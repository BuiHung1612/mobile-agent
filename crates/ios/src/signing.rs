//! Which (profile, certificate, team) the runner can be signed with, for
//! `mobipilot doctor`: the same rules `agent-ios/signing.py` applies when
//! `agent-ios/build.sh` signs the runner, read-only. Keep the two in step.
//!
//! A candidate is an unexpired development profile whose App ID allows the
//! runner's bundle identifier (exact, `TEAM.*` or a prefix wildcard), holding
//! a certificate the keychain lists as a valid identity, and, when a device
//! is named, listing that device. The profile's certificates are matched to
//! the keychain's by their bytes, so two certificates with one name are told
//! apart.

use std::io::Cursor;
use std::path::PathBuf;
use std::time::SystemTime;

use plist::Value;

use crate::identity::{Security, parse_certificates, parse_identities};
use crate::model::RUNNER_BUNDLE_ID;

/// Where Xcode keeps the installed profiles: Xcode 16 and later, then older.
const PROFILE_DIRS: [&str; 2] = [
    "Library/Developer/Xcode/UserData/Provisioning Profiles",
    "Library/MobileDevice/Provisioning Profiles",
];

/// One way to sign the runner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub team: String,
    /// The certificate's common name, never its hash.
    pub certificate: String,
    pub profile: String,
    /// The profile's expiry, `YYYY-MM-DD`.
    pub expires: String,
    /// `Some(true)` when a device was named and the profile lists it, `None`
    /// when no device was named.
    pub device: Option<bool>,
}

/// The candidates, and the profiles that were not one with their reason.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Analysis {
    pub candidates: Vec<Candidate>,
    pub skipped: Vec<(String, String)>,
}

impl Analysis {
    /// The teams with a candidate, each once, in order.
    pub fn teams(&self) -> Vec<String> {
        let mut teams: Vec<String> = Vec::new();
        for candidate in &self.candidates {
            if !teams.contains(&candidate.team) {
                teams.push(candidate.team.clone());
            }
        }
        teams.sort();
        teams
    }
}

/// Whether an App ID's pattern (the part after the team) allows the runner.
fn allows(pattern: &str) -> bool {
    pattern == RUNNER_BUNDLE_ID
        || pattern == "*"
        || pattern
            .strip_suffix('*')
            .is_some_and(|prefix| RUNNER_BUNDLE_ID.starts_with(prefix))
}

/// The candidates among `profiles` (each the plist `security cms -D` prints),
/// given the keychain's `find-identity -v` and `find-certificate -a -Z -p`
/// output.
pub fn analyse(
    profiles: &[Vec<u8>],
    identities: &str,
    certificates: &str,
    device: Option<&str>,
    now: SystemTime,
) -> Analysis {
    let identities = parse_identities(identities);
    let certificates = parse_certificates(certificates);
    let mut analysis = Analysis::default();
    for bytes in profiles {
        let Ok(Value::Dictionary(profile)) = Value::from_reader(Cursor::new(bytes)) else {
            continue;
        };
        let text = |key: &str| profile.get(key).and_then(Value::as_string);
        let name = text("Name").unwrap_or("(unnamed)").to_owned();
        let team = profile
            .get("TeamIdentifier")
            .and_then(Value::as_array)
            .and_then(|teams| teams.first())
            .and_then(Value::as_string)
            .unwrap_or_default()
            .to_owned();
        let entitlements = profile.get("Entitlements").and_then(Value::as_dictionary);
        let app_id = entitlements
            .and_then(|e| e.get("application-identifier"))
            .and_then(Value::as_string)
            .unwrap_or_default();
        let pattern = app_id.strip_prefix(&format!("{team}.")).unwrap_or(app_id);
        let development = !team.is_empty()
            && entitlements
                .and_then(|e| e.get("get-task-allow"))
                .and_then(Value::as_boolean)
                == Some(true);
        let expires = profile
            .get("ExpirationDate")
            .and_then(Value::as_date)
            .filter(|date| SystemTime::from(*date) > now)
            .map(|date| date.to_xml_format()[..10].to_owned());
        let name_of_valid = profile
            .get("DeveloperCertificates")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_data)
            .find_map(|der| {
                let (hash, _) = certificates.iter().find(|(_, held)| held == der)?;
                identities.iter().find(|(known, _)| known == hash)
            })
            .map(|(_, name)| name.clone());
        let listed = device.map(|device| {
            profile
                .get("ProvisionedDevices")
                .and_then(Value::as_array)
                .is_some_and(|devices| devices.iter().any(|d| d.as_string() == Some(device)))
        });
        let reason = if !development {
            Some("not a development profile".to_owned())
        } else if expires.is_none() {
            Some("expired".to_owned())
        } else if !allows(pattern) {
            Some(format!("its App ID does not allow {RUNNER_BUNDLE_ID}"))
        } else if name_of_valid.is_none() {
            Some("none of its certificates is a valid identity in the keychain".to_owned())
        } else if listed == Some(false) {
            Some("it does not list the device".to_owned())
        } else {
            None
        };
        match (reason, expires, name_of_valid) {
            (None, Some(expires), Some(certificate)) => analysis.candidates.push(Candidate {
                team,
                certificate: certificate
                    .strip_prefix("Apple Development: ")
                    .unwrap_or(&certificate)
                    .to_owned(),
                profile: name,
                expires,
                device: listed,
            }),
            (reason, _, _) => analysis.skipped.push((name, reason.unwrap_or_default())),
        }
    }
    analysis
}

/// The host's candidates, through `security` (each command ended after its
/// timeout) and the installed profiles; `Err` when the keychain could not be
/// listed.
pub fn host_signing(device: Option<&str>) -> Result<Analysis, String> {
    let security = Security::host();
    let identities = security.output(&["find-identity", "-v", "-p", "codesigning"])?;
    // A keychain without the certificate makes find-certificate exit 44.
    let certificates = security
        .output(&[
            "find-certificate",
            "-a",
            "-Z",
            "-p",
            "-c",
            "Apple Development",
        ])
        .unwrap_or_default();
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let mut paths: Vec<PathBuf> = PROFILE_DIRS
        .iter()
        .filter_map(|dir| std::fs::read_dir(home.join(dir)).ok())
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "mobileprovision"))
        .collect();
    paths.sort();
    let profiles: Vec<Vec<u8>> = paths
        .iter()
        .filter_map(|path| {
            let path = path.to_string_lossy();
            security.output(&["cms", "-D", "-i", &path]).ok()
        })
        .map(String::into_bytes)
        .collect();
    Ok(analyse(
        &profiles,
        &identities,
        &certificates,
        device,
        SystemTime::now(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use plist::{Dictionary, Value};
    use std::time::{Duration, UNIX_EPOCH};

    /// 2026-12-01T00:00:00Z.
    fn now() -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(1_796_083_200)
    }

    fn profile(
        name: &str,
        team: &str,
        app: &str,
        expires: &str,
        devices: &[&str],
        certs: &[&[u8]],
    ) -> Vec<u8> {
        let mut entitlements = Dictionary::new();
        entitlements.insert(
            "application-identifier".into(),
            format!("{team}.{app}").into(),
        );
        entitlements.insert("get-task-allow".into(), true.into());
        let mut dict = Dictionary::new();
        dict.insert("Name".into(), name.into());
        dict.insert("TeamIdentifier".into(), Value::Array(vec![team.into()]));
        dict.insert(
            "ExpirationDate".into(),
            Value::Date(plist::Date::from_xml_format(expires).expect("date")),
        );
        dict.insert(
            "ProvisionedDevices".into(),
            Value::Array(devices.iter().map(|d| (*d).into()).collect()),
        );
        dict.insert(
            "DeveloperCertificates".into(),
            Value::Array(certs.iter().map(|c| Value::Data(c.to_vec())).collect()),
        );
        dict.insert("Entitlements".into(), Value::Dictionary(entitlements));
        let mut out = Vec::new();
        plist::to_writer_xml(&mut out, &Value::Dictionary(dict)).expect("xml");
        out
    }

    const FUTURE: &str = "2027-06-01T00:00:00Z";
    const PAST: &str = "2026-11-30T00:00:00Z";
    /// Two listed identities with one name, and a third of another team;
    /// their certificates' bytes are `cert-a`, `cert-a2` and `cert-b`.
    const IDENTITIES: &str = "  1) 00000000000000000000000000000000000000A1 \"Apple Development: Placeholder One (PLACEHOLD1)\"\n  2) 00000000000000000000000000000000000000A2 \"Apple Development: Placeholder One (PLACEHOLD1)\"\n  3) 00000000000000000000000000000000000000B1 \"Apple Development: Placeholder Two (PLACEHOLD2)\"\n     3 valid identities found\n";
    const CERTIFICATES: &str = "SHA-1 hash: 00000000000000000000000000000000000000A1\n-----BEGIN CERTIFICATE-----\nY2VydC1h\n-----END CERTIFICATE-----\nSHA-1 hash: 00000000000000000000000000000000000000A2\n-----BEGIN CERTIFICATE-----\nY2VydC1hMg==\n-----END CERTIFICATE-----\nSHA-1 hash: 00000000000000000000000000000000000000B1\n-----BEGIN CERTIFICATE-----\nY2VydC1i\n-----END CERTIFICATE-----\n";

    fn run(profiles: &[Vec<u8>], device: Option<&str>) -> Analysis {
        analyse(profiles, IDENTITIES, CERTIFICATES, device, now())
    }

    #[test]
    fn one_wildcard_profile_with_a_valid_certificate_is_one_candidate_without_the_hash() {
        let analysis = run(
            &[profile(
                "wild",
                "TEAMPLACE1",
                "*",
                FUTURE,
                &[],
                &[b"cert-a"],
            )],
            None,
        );
        assert_eq!(
            analysis.candidates,
            vec![Candidate {
                team: "TEAMPLACE1".into(),
                certificate: "Placeholder One (PLACEHOLD1)".into(),
                profile: "wild".into(),
                expires: "2027-06-01".into(),
                device: None,
            }]
        );
        assert_eq!(analysis.teams(), vec!["TEAMPLACE1".to_owned()]);
    }

    #[test]
    fn two_teams_are_two_candidates_to_choose_between() {
        let analysis = run(
            &[
                profile("one", "TEAMPLACE1", "*", FUTURE, &[], &[b"cert-a"]),
                profile(
                    "two",
                    "TEAMPLACE2",
                    "dev.mobipilot.*",
                    FUTURE,
                    &[],
                    &[b"cert-b"],
                ),
            ],
            None,
        );
        assert_eq!(
            analysis.teams(),
            vec!["TEAMPLACE1".to_owned(), "TEAMPLACE2".to_owned()]
        );
    }

    #[test]
    fn expired_foreign_and_certificateless_profiles_are_skipped_with_their_reason() {
        let analysis = run(
            &[
                profile("old", "TEAMPLACE1", "*", PAST, &[], &[b"cert-a"]),
                profile(
                    "other",
                    "TEAMPLACE1",
                    "com.example.other",
                    FUTURE,
                    &[],
                    &[b"cert-a"],
                ),
                profile("nocert", "TEAMPLACE1", "*", FUTURE, &[], &[b"cert-unknown"]),
            ],
            None,
        );
        assert!(analysis.candidates.is_empty());
        let reasons: Vec<(&str, &str)> = analysis
            .skipped
            .iter()
            .map(|(name, why)| (name.as_str(), why.as_str()))
            .collect();
        assert_eq!(
            reasons,
            vec![
                ("old", "expired"),
                ("other", "its App ID does not allow dev.mobipilot.runner"),
                (
                    "nocert",
                    "none of its certificates is a valid identity in the keychain"
                ),
            ]
        );
    }

    #[test]
    fn a_duplicate_certificate_name_is_matched_by_the_profile_s_bytes() {
        // The profile holds only the second certificate of the name; both
        // are listed valid, so the profile is a candidate either way, and a
        // certificate the keychain lacks never makes one.
        let analysis = run(
            &[profile("p", "TEAMPLACE1", "*", FUTURE, &[], &[b"cert-a2"])],
            None,
        );
        assert_eq!(analysis.candidates.len(), 1);
        let analysis = analyse(
            &[profile("p", "TEAMPLACE1", "*", FUTURE, &[], &[b"cert-a"])],
            "  1) 00000000000000000000000000000000000000A2 \"Apple Development: Placeholder One (PLACEHOLD1)\"\n",
            CERTIFICATES,
            None,
            now(),
        );
        assert!(analysis.candidates.is_empty(), "{analysis:?}");
    }

    #[test]
    fn a_named_device_keeps_only_the_profiles_that_list_it() {
        let analysis = run(
            &[
                profile(
                    "no phone",
                    "TEAMPLACE1",
                    "*",
                    FUTURE,
                    &["FAKE-IOS-DEVICE-2"],
                    &[b"cert-a"],
                ),
                profile(
                    "phone",
                    "TEAMPLACE2",
                    "*",
                    FUTURE,
                    &["FAKE-IOS-DEVICE-1"],
                    &[b"cert-b"],
                ),
            ],
            Some("FAKE-IOS-DEVICE-1"),
        );
        assert_eq!(analysis.teams(), vec!["TEAMPLACE2".to_owned()]);
        assert_eq!(analysis.candidates[0].device, Some(true));
        assert_eq!(analysis.skipped.len(), 1);
    }
}
