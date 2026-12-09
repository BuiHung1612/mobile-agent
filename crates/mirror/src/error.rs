//! Errors the mirror reports, each with a stable snake_case code.

use core::fmt;
use std::time::Duration;

use protocol::event::Stream;

use crate::backend::{BackendError, BackendInfo};
use crate::refs::Ref;
use crate::snapshot::Role;
use crate::wait::{Condition, Selector, SnapshotSummary};

/// Codes of the errors the mirror raises itself. Backend errors keep the
/// driver's code.
pub mod code {
    /// The ref's element no longer exists, or the ref was issued before the
    /// replica was rebuilt; the message says to take a new snapshot.
    pub const STALE_REF: &str = "stale_ref";
    /// The input is not a ref this mirror issued.
    pub const UNKNOWN_REF: &str = "unknown_ref";
    /// The ref's element exists but a modal, such as an alert, or a view
    /// drawn over it, such as a fixed footer, covers it.
    pub const ELEMENT_COVERED: &str = "element_covered";
    /// The ref's element exists but lies outside the visible area.
    pub const ELEMENT_OFFSCREEN: &str = "element_offscreen";
    /// A wait's condition did not hold before its timeout.
    pub const WAIT_TIMEOUT: &str = "wait_timeout";
    /// The target has no frame to return.
    pub const NO_FRAME: &str = "no_frame";
    /// The target's connection is gone. The same code as the protocol's.
    pub const DISCONNECTED: &str = protocol::code::DISCONNECTED;
    /// The mirror's cancel flag was raised while it waited
    /// ([`crate::Mirror::cancel_on`]).
    pub const CANCELLED: &str = "cancelled";
}

/// Why a ref is stale.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StaleCause {
    /// Its element left the screen.
    Removed,
    /// The mirror rebuilt its replica after it was issued.
    Resync(ResyncCause),
}

/// Why the mirror rebuilt its replica (spec: Resynchronization).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResyncCause {
    /// A lossless event stream skipped numbers, seen by the mirror or
    /// reported by the driver.
    Gap {
        stream: Stream,
        expected: u64,
        received: u64,
    },
    /// The driver switched tree backends.
    Backend(BackendInfo),
    /// A new connection to the target.
    Reconnected,
}

impl fmt::Display for ResyncCause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ResyncCause::Gap {
                stream,
                expected,
                received,
            } => write!(
                f,
                "a gap in the {stream} event stream (expected {expected}, received {received})"
            ),
            ResyncCause::Backend(backend) => {
                write!(f, "a switch to the {} tree backend", backend.name)
            }
            ResyncCause::Reconnected => f.write_str("a reconnection to the target"),
        }
    }
}

/// Why a mirror operation failed.
#[derive(Clone, Debug, PartialEq)]
pub enum MirrorError {
    /// A ref whose element is gone.
    StaleRef {
        reference: Ref,
        cause: StaleCause,
        /// The element's role and name when the ref was issued.
        was: Option<(Role, String)>,
    },
    /// Not a ref this mirror issued.
    UnknownRef(String),
    /// The ref's element is covered, by a modal or, when `drawn_over`, by
    /// a view drawn over it, named by `by`.
    Covered {
        reference: Ref,
        by: String,
        drawn_over: bool,
    },
    /// The ref's element is scrolled out of view.
    Offscreen { reference: Ref },
    /// A wait timed out; the summary shows the screen it saw last.
    WaitTimeout {
        // OR/index selectors should not enlarge every successful Result's stack footprint.
        selector: Box<Selector>,
        condition: Condition,
        waited: Duration,
        summary: Box<SnapshotSummary>,
    },
    /// No frame is available: the target has no frame stream, or no frame
    /// arrived yet.
    NoFrame,
    /// The driver failed; its error is passed through.
    Backend(BackendError),
    /// The target is gone.
    Disconnected(String),
    /// The cancel flag was raised while the mirror waited.
    Cancelled,
}

impl MirrorError {
    /// The stable machine-readable code.
    pub fn code(&self) -> &str {
        match self {
            MirrorError::StaleRef { .. } => code::STALE_REF,
            MirrorError::UnknownRef(_) => code::UNKNOWN_REF,
            MirrorError::Covered { .. } => code::ELEMENT_COVERED,
            MirrorError::Offscreen { .. } => code::ELEMENT_OFFSCREEN,
            MirrorError::WaitTimeout { .. } => code::WAIT_TIMEOUT,
            MirrorError::NoFrame => code::NO_FRAME,
            MirrorError::Backend(e) => &e.code,
            MirrorError::Disconnected(_) => code::DISCONNECTED,
            MirrorError::Cancelled => code::CANCELLED,
        }
    }

    /// Whether the same operation can succeed when repeated.
    pub fn retryable(&self) -> bool {
        match self {
            MirrorError::Backend(e) => e.retryable,
            MirrorError::WaitTimeout { .. } | MirrorError::NoFrame | MirrorError::Cancelled => true,
            MirrorError::StaleRef { .. }
            | MirrorError::UnknownRef(_)
            | MirrorError::Covered { .. }
            | MirrorError::Offscreen { .. }
            | MirrorError::Disconnected(_) => false,
        }
    }
}

/// What to add when `by`, the name of what covers an element, is React
/// Native's development LogBox banner ("Open debugger to view warnings"),
/// which a development build draws over the bottom of the app: it goes away
/// when its own dismiss control is closed, which nothing here taps.
pub fn dev_overlay_advice(by: &str) -> Option<&'static str> {
    let by = by.to_lowercase();
    ["open debugger", "view warnings", "logbox"]
        .iter()
        .any(|marker| by.contains(marker))
        .then_some(
            " (this is React Native's LogBox banner of a development build; close it through its dismiss control, the x or Dismiss button at its edge, which `snapshot -i --hints` lists even without a name; nothing was tapped for you)",
        )
}

impl fmt::Display for MirrorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MirrorError::StaleRef {
                reference,
                cause,
                was,
            } => {
                let what = match was {
                    Some((role, name)) if !name.is_empty() => format!("{role} {name:?}"),
                    Some((role, _)) => role.to_string(),
                    None => "element".to_owned(),
                };
                let why = match cause {
                    StaleCause::Removed => {
                        format!(
                            "the {what} it named is no longer on the screen (a ref belongs to the listing it came from, and an earlier action, as a click before this one on the same line, changed the screen)"
                        )
                    }
                    StaleCause::Resync(resync) => format!(
                        "the mirror rebuilt its view of the screen after {resync}, which invalidates refs issued before"
                    ),
                };
                write!(
                    f,
                    "{reference} is stale: {why}. Take a new snapshot (snapshot -i) and use its refs, or aim by a selector"
                )
            }
            MirrorError::UnknownRef(input) => write!(
                f,
                "{input} is not a ref from this target's snapshots; take a snapshot and use the refs it prints, such as @e1"
            ),
            // A tap on what a view drawn over the element holds would press
            // it, as a heading under a consent screen's footer would accept
            // the consent, so the advice is to move the element instead.
            MirrorError::Covered {
                reference,
                by,
                drawn_over: true,
            } => write!(
                f,
                "{reference} lies under the {by}, which a tap there would land on; scroll it out from under the {by}, or close what covers it, then take a new snapshot{}",
                dev_overlay_advice(by).unwrap_or_default()
            ),
            MirrorError::Covered { reference, by, .. } => write!(
                f,
                "{reference} is covered by the {by}; act on the {by} first, then take a new snapshot{}",
                dev_overlay_advice(by).unwrap_or_default()
            ),
            MirrorError::Offscreen { reference } => write!(
                f,
                "{reference} is scrolled out of view; scroll it into view and take a new snapshot"
            ),
            MirrorError::WaitTimeout {
                selector,
                condition,
                waited,
                summary,
            } => write!(
                f,
                "waited {} ms for {selector} to {}; the screen now shows {summary}",
                waited.as_millis(),
                condition.name()
            ),
            MirrorError::NoFrame => f.write_str(
                "no frame is available from this target yet; take a screenshot instead or retry once frames stream",
            ),
            MirrorError::Backend(e) => write!(f, "{}", e.message),
            MirrorError::Disconnected(why) => write!(
                f,
                "the target is disconnected ({why}); reconnect to it before acting"
            ),
            MirrorError::Cancelled => f.write_str("the wait was cancelled"),
        }
    }
}

impl std::error::Error for MirrorError {}

impl From<BackendError> for MirrorError {
    fn from(e: BackendError) -> MirrorError {
        MirrorError::Backend(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_react_native_logbox_banner_cover_says_how_to_dismiss_it() {
        let by = "overlay \"Open debugger to view warnings.\"";
        let covered = MirrorError::Covered {
            reference: crate::refs::Ref(5),
            by: by.to_owned(),
            drawn_over: true,
        }
        .to_string();
        assert!(covered.contains(by) && covered.contains("LogBox") && covered.contains("dismiss"));
        let other = MirrorError::Covered {
            reference: crate::refs::Ref(5),
            by: "dialog \"Sign in\"".to_owned(),
            drawn_over: false,
        }
        .to_string();
        assert!(!other.contains("LogBox"), "{other}");
    }
}
