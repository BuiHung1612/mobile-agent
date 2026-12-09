//! The runner's agent (design D20, spec `ios-device-driver`): the device
//! protocol of `crates/protocol` served from inside an XCTest bundle on a
//! physical iPhone. `build.sh` links this crate, built as a static library
//! for `aarch64-apple-ios`, with the Objective-C shim (`shim/Runner.m`) into
//! the runner's test bundle; `README.md` describes the bundle.
//!
//! - [`server`] listens on the loopback port, or on the one address the host
//!   passes at launch, and serves the protocol's
//!   `AgentSession` to one host connection at a time, every request on one
//!   worker thread.
//! - [`dispatch`] maps the requests onto the shim's XCTest calls.
//! - [`shim`] declares those calls; off iOS they fail, so the crate builds
//!   and tests on the host.
//! - [`xctree`] turns XCTest's snapshot of the foreground application, which
//!   the shim hands over as JSON, into the Simulator reader's
//!   [`simulator_reader::elements::Element`]s, which the reader's conversion
//!   turns into the protocol's snapshot.

pub mod dispatch;
pub mod server;
pub mod shim;
pub mod xctree;

/// Starts the runner's listener with the shim's calls and returns at once:
/// 0 when it listens, 1 when it cannot, 2 when `bind` or `peer` is refused
/// by [`listen_plan`]. `bind` and `peer` are the shim's reads of
/// [`BIND_ENV`] and [`PEER_ENV`], NUL-terminated UTF-8 or null when unset.
/// On a failure `*err` is set to a malloc'd message the caller frees with
/// `ma_free`. The shim's test method calls it once.
///
/// # Safety
///
/// `bind` and `peer` are null or point to NUL-terminated strings, and `err`
/// is null or points to a writable pointer.
#[cfg(target_os = "ios")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn agent_ios_start(
    port: u16,
    bind: *const std::ffi::c_char,
    peer: *const std::ffi::c_char,
    err: *mut *mut std::ffi::c_char,
) -> i32 {
    let text = |p: *const std::ffi::c_char| {
        // SAFETY: the caller's contract.
        (!p.is_null()).then(|| unsafe { std::ffi::CStr::from_ptr(p) }.to_string_lossy())
    };
    let fail = |status: i32, message: String| {
        eprintln!("mobipilot runner: {message}");
        if !err.is_null()
            && let Ok(c) = std::ffi::CString::new(message)
        {
            // SAFETY: `err` is writable; the caller frees with free(3).
            unsafe { *err = libc::strdup(c.as_ptr()) };
        }
        status
    };
    let plan = match listen_plan(port, text(bind).as_deref(), text(peer).as_deref()) {
        Ok(plan) => plan,
        Err(message) => return fail(2, message),
    };
    match server::start(
        plan.address,
        plan.peer,
        dispatch::Dispatcher::new(shim::Xct),
    ) {
        Ok(_) => 0,
        Err(error) => fail(1, format!("cannot listen on {}: {error}", plan.address)),
    }
}

/// The environment variable the host sets, through the test manager's
/// launch environment, to the one address the runner listens on instead of
/// the loopback: the tunnel's device-side address (`ios::BIND_ENV`).
pub const BIND_ENV: &str = "MOBIPILOT_RUNNER_BIND";

/// The environment variable that names the only address a connection may
/// come from when [`BIND_ENV`] is set: the tunnel's host-side address
/// (`ios::PEER_ENV`).
pub const PEER_ENV: &str = "MOBIPILOT_RUNNER_PEER";

/// Where the runner listens and whom it serves.
#[derive(Debug, PartialEq, Eq)]
pub struct ListenPlan {
    pub address: std::net::SocketAddr,
    /// The only address a connection may come from; any when `None`, which
    /// is the loopback case.
    pub peer: Option<std::net::IpAddr>,
}

/// What the runner listens on, from the values of [`BIND_ENV`] and
/// [`PEER_ENV`] (`None` or empty when unset). Unset gives today's listener,
/// the loopback on `port`, which any local connection reaches. A set
/// address must be one a point-to-point tunnel or the device itself can
/// have: loopback, private, unique-local or link-local, never the
/// unspecified address, a multicast one or a public one, so that no value
/// can make the runner listen on `0.0.0.0`, `::` or a public interface.
/// The runner's protocol injects input, so past the loopback a peer
/// address, which must be valid too, is what the listener serves.
pub fn listen_plan(
    port: u16,
    bind: Option<&str>,
    peer: Option<&str>,
) -> Result<ListenPlan, String> {
    use std::net::{IpAddr, Ipv4Addr};
    fn given(value: Option<&str>) -> Option<&str> {
        value.map(str::trim).filter(|v| !v.is_empty())
    }
    let Some(bind) = given(bind) else {
        return Ok(ListenPlan {
            address: (Ipv4Addr::LOCALHOST, port).into(),
            peer: None,
        });
    };
    let parse = |name: &str, value: &str| -> Result<IpAddr, String> {
        let ip: IpAddr = value
            .parse()
            .map_err(|_| format!("{name}={value:?} is not an IP address"))?;
        let local = match ip.to_canonical() {
            IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
            IpAddr::V6(v6) => {
                v6.is_loopback() || v6.is_unique_local() || v6.is_unicast_link_local()
            }
        };
        if ip.is_unspecified() || ip.is_multicast() || !local {
            return Err(format!(
                "{name}={value:?} is not a loopback, private, unique-local or link-local \
                 address, which is all the runner listens on or serves"
            ));
        }
        Ok(ip)
    };
    let address = parse(BIND_ENV, bind)?;
    let peer = given(peer)
        .map(|value| parse(PEER_ENV, value))
        .transpose()?;
    Ok(ListenPlan {
        address: (address, port).into(),
        peer,
    })
}

/// The name the runner's hello puts before its version, which the driver
/// checks (`ios::RUNNER_NAME`).
pub const NAME: &str = "mobipilot-ios-runner";

/// The runner's version, from `VERSION` (`build.rs`).
pub const VERSION: &str = env!("AGENT_IOS_VERSION");

/// The runner's name and version, as its hello announces them.
pub const AGENT: &str = concat!("mobipilot-ios-runner ", env!("AGENT_IOS_VERSION"));

/// The port the runner listens on, on the loopback, which the host reaches
/// through usbmuxd's `Connect`, or on the address of [`BIND_ENV`], which the
/// host reaches through the tunnel (`ios::RUNNER_PORT`).
pub const PORT: u16 = 27183;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hello_names_the_runner_and_the_version_file() {
        let file = include_str!("../VERSION").trim();
        assert_eq!(VERSION, file);
        assert_eq!(AGENT, format!("{NAME} {file}"));
    }

    fn plan(bind: Option<&str>, peer: Option<&str>) -> Result<ListenPlan, String> {
        listen_plan(PORT, bind, peer)
    }

    #[test]
    fn without_the_variable_the_runner_listens_on_the_loopback_as_before() {
        for unset in [None, Some(""), Some("  ")] {
            assert_eq!(
                plan(unset, None),
                Ok(ListenPlan {
                    address: "127.0.0.1:27183".parse().unwrap(),
                    peer: None
                })
            );
        }
        // A peer without a bind is ignored: the loopback serves any local
        // connection, as it always did.
        assert_eq!(plan(None, Some("fd00::2")).unwrap().peer, None);
    }

    #[test]
    fn a_tunnel_looking_address_is_accepted_with_its_peer() {
        let ok = plan(Some("fd00:db8::1"), Some("fd00:db8::2")).unwrap();
        assert_eq!(ok.address, "[fd00:db8::1]:27183".parse().unwrap());
        assert_eq!(ok.peer, Some("fd00:db8::2".parse().unwrap()));
        for bind in ["fe80::1", "::1", "10.8.0.1", "192.168.4.2", "169.254.1.1"] {
            assert!(plan(Some(bind), None).is_ok(), "{bind}");
        }
    }

    #[test]
    fn unspecified_public_multicast_and_garbage_addresses_are_refused() {
        for bind in [
            "0.0.0.0",
            "::",
            "8.8.8.8",
            "2001:db8::1",
            "ff02::1",
            "224.0.0.1",
            "::ffff:8.8.8.8",
            "localhost",
            "fd00::1%en0",
            "not an address",
        ] {
            let error = plan(Some(bind), None).expect_err(bind);
            assert!(error.contains(BIND_ENV), "{bind}: {error}");
        }
        let error = plan(Some("fd00:db8::1"), Some("::")).expect_err("an unspecified peer");
        assert!(error.contains(PEER_ENV), "{error}");
        assert!(plan(Some("fd00:db8::1"), Some("peer")).is_err());
    }
}
