//! Reads of a protocol tree that the Simulator driver and the physical
//! iPhone driver share, free of either platform's crate.

use mirror::Point;
use mirror::backend::NodeHandle;
use protocol::snapshot::{Node, NodeFlags, Snapshot, WindowType};

/// Whether an application window of `snapshot` has a focused editable node.
pub(crate) fn has_focused_field(snapshot: &Snapshot) -> bool {
    let focused = NodeFlags::FOCUSED | NodeFlags::EDITABLE;
    snapshot
        .windows
        .iter()
        .filter(|window| window.kind != WindowType::INPUT_METHOD)
        .filter_map(|window| window.root.as_ref())
        .any(|root| find(root, |node| node.flags.contains(focused)).is_some())
}

/// The first node under `root`, in pre-order, that `wanted` accepts.
pub(crate) fn find(root: &Node, wanted: impl Fn(&Node) -> bool) -> Option<&Node> {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if wanted(node) {
            return Some(node);
        }
        stack.extend(node.children.iter().rev());
    }
    None
}

/// The middle of the node `handle` names in `snapshot`, in points.
pub(crate) fn node_center(snapshot: &Snapshot, scale: f64, handle: NodeHandle) -> Option<Point> {
    let window = snapshot
        .windows
        .iter()
        .find(|window| window.id == handle.window)?;
    let node = find(window.root.as_ref()?, |node| node.id == handle.node)?;
    let bounds = node.bounds;
    Some(Point::new(
        f64::from(bounds.left + bounds.right) / 2.0 / scale,
        f64::from(bounds.top + bounds.bottom) / 2.0 / scale,
    ))
}
