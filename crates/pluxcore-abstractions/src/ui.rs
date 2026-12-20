//! UI declaration protocol.
//!
//! Business plugins declare UI structure; a renderer plugin draws it.
//! miuix is the default renderer and can be swapped or omitted (on the
//! server, declarations become APIs). The kernel never renders.

use serde::{Deserialize, Serialize};

/// One node in a declared UI tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum UiNode {
    /// Vertical stack of children.
    Column {
        /// Child nodes.
        children: Vec<UiNode>,
    },
    /// Horizontal stack of children.
    Row {
        /// Child nodes.
        children: Vec<UiNode>,
    },
    /// Static text.
    Text {
        /// Text content.
        content: String,
    },
    /// Tappable button; activation emits an event with this action id.
    Button {
        /// Button label.
        label: String,
        /// Action id sent back to the declaring plugin.
        action: String,
    },
    /// Text input bound to a field id.
    Input {
        /// Field id the value is reported under.
        field: String,
        /// Placeholder hint.
        placeholder: String,
    },
    /// Scrollable list of declared items.
    List {
        /// Item nodes.
        items: Vec<UiNode>,
    },
    /// Escape hatch: a custom component only a specific renderer knows.
    /// Renderers that do not know it must skip it, never crash.
    Custom {
        /// Component name, namespaced by its provider plugin.
        component: String,
        /// Opaque JSON props.
        props: String,
    },
}

impl UiNode {
    /// Total node count in this tree (for renderer budgeting).
    #[must_use]
    pub fn node_count(&self) -> usize {
        match self {
            UiNode::Column { children } | UiNode::Row { children } => {
                1 + children.iter().map(UiNode::node_count).sum::<usize>()
            }
            UiNode::List { items } => 1 + items.iter().map(UiNode::node_count).sum::<usize>(),
            _ => 1,
        }
    }
}

/// A renderer plugin: turns declared UI into something visible.
/// Implemented by miuix (default), Material, iOS style, Web, or a
/// headless API renderer on the server.
pub trait Renderer {
    /// Renderer name, e.g. `miuix`.
    fn name(&self) -> &str;
    /// Render a declared tree for a plugin. Unknown custom components
    /// are skipped, never fatal.
    fn render(&mut self, plugin_id: &str, tree: &UiNode);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_roundtrips_through_json() {
        let tree = UiNode::Column {
            children: vec![
                UiNode::Text {
                    content: "hello".into(),
                },
                UiNode::Button {
                    label: "Go".into(),
                    action: "go".into(),
                },
            ],
        };
        let json = serde_json::to_string(&tree).unwrap();
        let back: UiNode = serde_json::from_str(&json).unwrap();
        assert_eq!(tree, back);
        assert_eq!(tree.node_count(), 3);
    }
}
