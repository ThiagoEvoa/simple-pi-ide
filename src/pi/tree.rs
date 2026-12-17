//! SPI-044: parse Pi's validated session tree (`get_tree` result) into the
//! view model. The tree and the live current position come from Pi's own RPC
//! data; the IDE never reconstructs or edits session history to present them.

use serde_json::Value;

/// One node of Pi's validated session tree.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TreeNode {
    pub id: String,
    pub parent_id: Option<String>,
    /// The entry type as Pi reports it (`message`, `model_change`, ...).
    pub kind: String,
    /// An honest human-readable line for the entry, derived only from the
    /// entry data Pi reported.
    pub summary: String,
    pub children: Vec<Self>,
}

/// The validated tree plus the live current position (`leafId`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SessionTree {
    pub leaf_id: Option<String>,
    pub nodes: Vec<TreeNode>,
}

/// SPI-044: honest outcomes for tree reads and navigation confirmation.
/// None of them change the session or its history.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum TreeFailure {
    /// A read-only RPC failed or answered with a shape that was not parsed.
    Unavailable,
    /// The supported navigation operation was not available in this launch.
    Unsupported,
    /// Pi did not move the current position to the selected entry.
    Rejected,
}

impl TreeFailure {
    pub(crate) const fn message(self) -> &'static str {
        match self {
            Self::Unavailable => {
                "Pi could not answer the read-only session-tree request. Nothing about the session was changed; close and retry, or inspect the session in Pi."
            }
            Self::Unsupported => {
                "Tree navigation is unavailable: this Pi launch did not register the IDE's internal navigation command. Nothing was sent and the current branch is unchanged."
            }
            Self::Rejected => {
                "Pi did not move the current position to the selected entry. Nothing was changed; the previous branch remains active."
            }
        }
    }
}

impl SessionTree {
    /// Flatten the tree into display rows: `(depth, node)` in document order.
    pub(crate) fn rows(&self) -> Vec<(usize, &TreeNode)> {
        let mut rows = Vec::new();
        flatten(&self.nodes, 0, &mut rows);
        rows
    }

    /// Whether a node forks the history into more than one child branch.
    pub(crate) const fn is_branch(&self, node: &TreeNode) -> bool {
        node.children.len() > 1
    }
}

fn flatten<'a>(nodes: &'a [TreeNode], depth: usize, rows: &mut Vec<(usize, &'a TreeNode)>) {
    for node in nodes {
        rows.push((depth, node));
        flatten(&node.children, depth + 1, rows);
    }
}

/// Parse a verified `get_tree` response payload. A malformed or missing shape
/// is an honest failure, never a guessed tree.
pub(crate) fn parse_tree(data: &Value) -> Result<SessionTree, ()> {
    let leaf_id = data
        .get("leafId")
        .and_then(|leaf| leaf.as_str())
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    // `leafId` is either a string or null; anything else is malformed.
    if let Some(leaf) = data.get("leafId")
        && !leaf.is_null()
        && leaf.as_str().is_none()
    {
        return Err(());
    }
    let nodes_value = data.get("tree").and_then(Value::as_array).ok_or(())?;
    let mut nodes = Vec::with_capacity(nodes_value.len());
    for node in nodes_value {
        nodes.push(parse_node(node).ok_or(())?);
    }
    Ok(SessionTree { leaf_id, nodes })
}

fn parse_node(node: &Value) -> Option<TreeNode> {
    let entry = node.get("entry")?;
    let id = entry.get("id").and_then(Value::as_str)?;
    if id.is_empty() {
        return None;
    }
    let kind = entry.get("type").and_then(Value::as_str)?;
    let parent_id = entry
        .get("parentId")
        .and_then(Value::as_str)
        .filter(|parent| !parent.is_empty())
        .map(str::to_owned);
    let mut summary = summarize(entry, kind)?;
    // A resolved node label (from a label entry) belongs in the row.
    if let Some(label) = node.get("label").and_then(Value::as_str)
        && !label.is_empty()
    {
        summary.push_str(" · label: ");
        summary.push_str(label);
    }
    let children = node
        .get("children")
        .and_then(Value::as_array)?
        .iter()
        .map(parse_node)
        .collect::<Option<Vec<_>>>()?;
    Some(TreeNode {
        id: id.to_owned(),
        parent_id,
        kind: kind.to_owned(),
        summary,
        children,
    })
}

/// An honest summary line per entry type, using only data Pi reported.
fn summarize(entry: &Value, kind: &str) -> Option<String> {
    let truncate = |value: String| -> String {
        const LIMIT: usize = 96;
        if value.chars().count() <= LIMIT {
            value
        } else {
            let mut short: String = value.chars().take(LIMIT).collect();
            short.push('…');
            short
        }
    };
    Some(match kind {
        "message" => {
            let message = entry.get("message")?;
            let role = message.get("role").and_then(Value::as_str)?;
            match role {
                "user" | "assistant" | "custom" => {
                    let body = message
                        .get("content")
                        .map(|content| match content {
                            Value::String(body) => body.clone(),
                            Value::Array(blocks) => blocks
                                .iter()
                                .filter(|block| {
                                    block.get("type").and_then(Value::as_str) == Some("text")
                                })
                                .filter_map(|block| block.get("text").and_then(Value::as_str))
                                .collect::<Vec<_>>()
                                .join(" "),
                            _ => String::new(),
                        })
                        .unwrap_or_default();
                    let body = body.trim();
                    if body.is_empty() {
                        format!("{role} message")
                    } else {
                        truncate(format!("{role}: {body}"))
                    }
                }
                "toolResult" => "tool result".to_owned(),
                other => format!("{other} message"),
            }
        }
        "thinking_level_change" => {
            let level = entry
                .get("thinkingLevel")
                .and_then(Value::as_str)
                .unwrap_or("?");
            format!("thinking level: {level}")
        }
        "model_change" => format!(
            "model: {}/{}",
            entry.get("provider").and_then(Value::as_str).unwrap_or("?"),
            entry.get("modelId").and_then(Value::as_str).unwrap_or("?")
        ),
        "compaction" => "compaction summary".to_owned(),
        "branch_summary" => "branch summary".to_owned(),
        "label" => {
            let label = entry.get("label").and_then(Value::as_str).unwrap_or("");
            if label.is_empty() {
                "label removed".to_owned()
            } else {
                truncate(format!("label: {label}"))
            }
        }
        "session_info" => match entry.get("name").and_then(Value::as_str) {
            Some(name) if !name.is_empty() => truncate(format!("session name: {name}")),
            _ => "session information".to_owned(),
        },
        "custom" => match entry.get("customType").and_then(Value::as_str) {
            Some(custom) => truncate(format!("custom entry: {custom}")),
            None => "custom entry".to_owned(),
        },
        "usage" => match entry.get("kind").and_then(Value::as_str) {
            Some(category) => truncate(format!("usage: {category}")),
            None => "usage record".to_owned(),
        },
        other => other.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> Value {
        json!({
            "leafId": "b1",
            "tree": [{
                "entry": {"type": "message", "id": "a1", "parentId": null, "timestamp": "t",
                          "message": {"role": "user", "content": "first question"}},
                "children": [
                    {"entry": {"type": "message", "id": "a2", "parentId": "a1", "timestamp": "t",
                               "message": {"role": "assistant", "provider": "p", "model": "m",
                                           "content": [{"type": "text", "text": "first answer"}],
                                           "stopReason": "stop"}},
                     "children": []},
                    {"entry": {"type": "message", "id": "b1", "parentId": "a1", "timestamp": "t",
                               "message": {"role": "user", "content": "branched question"}},
                     "children": []}
                ]
            }]
        })
    }

    #[test]
    fn parses_current_position_and_branches() {
        let tree = parse_tree(&fixture()).expect("fixture parses");
        assert_eq!(tree.leaf_id.as_deref(), Some("b1"));
        assert_eq!(tree.nodes.len(), 1);
        let root = &tree.nodes[0];
        assert_eq!(root.id, "a1");
        assert_eq!(root.parent_id, None);
        assert!(
            tree.is_branch(root),
            "a node forking two children is a branch"
        );
        assert_eq!(root.summary, "user: first question");
        let rows = tree.rows();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1].0, 1);
        assert_eq!(rows[2].0, 1);
        assert_eq!(rows[2].1.summary, "user: branched question");
        assert!(!tree.is_branch(rows[1].1), "a single child is not a fork");
    }

    #[test]
    fn missing_leaf_and_malformed_shapes_fail_honestly() {
        // A null leafId is a valid empty session position.
        let empty = parse_tree(&json!({"leafId": null, "tree": []})).expect("empty parses");
        assert_eq!(empty.leaf_id, None);
        assert!(empty.nodes.is_empty());
        // A missing tree or a broken node is not guessed into a view.
        assert!(parse_tree(&json!({"leafId": "a1"})).is_err());
        assert!(parse_tree(&json!({"tree": [{"children": []}]})).is_err());
        assert!(parse_tree(&json!({"leafId": 7, "tree": []})).is_err());
    }

    #[test]
    fn summarizes_state_entries_without_inventing_text() {
        let data = json!({
            "leafId": null,
            "tree": [{
                "entry": {"type": "model_change", "id": "m1", "parentId": null, "timestamp": "t",
                          "provider": "anthropic", "modelId": "claude-x"},
                "children": [{
                    "entry": {"type": "thinking_level_change", "id": "t1", "parentId": "m1",
                              "timestamp": "t", "thinkingLevel": "high"},
                    "children": [],
                    "label": "deep"
                }]
            }]
        });
        let tree = parse_tree(&data).expect("state entries parse");
        let rows = tree.rows();
        assert_eq!(rows[0].1.summary, "model: anthropic/claude-x");
        assert_eq!(rows[1].1.summary, "thinking level: high · label: deep");
    }
}
