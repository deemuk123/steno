//! The hook a coding assistant calls around its tool calls.
//!
//! Two events are handled, both in the JSON shape Claude Code sends on stdin:
//!
//! * **After a tool ran** (`PostToolUse`): if the tool's text output packs to
//!   fewer tokens, answer with the packed form so the model reads that
//!   instead. Otherwise answer nothing, and the output stays as it is.
//! * **Before a tool runs** (`PreToolUse`): if the model wrote one of this
//!   session's aliases into the tool's input (it copied `§3/main.rs` out of a
//!   packed listing into a command), put the full text back.
//!
//! The rule for every failure is the same: answer nothing. A missing field,
//! unreadable state or an unknown tool leaves the tool call exactly as it
//! would have been without steno.

pub mod install;
pub mod state;

use crate::pack::{pack, PackOptions};
use serde_json::{json, Map, Value};
use state::SessionState;

/// Set to any non-empty value to turn the hook off without uninstalling it.
pub const OFF_VAR: &str = "STENO_OFF";

/// Tools whose output is packed, with the field of the tool's result that
/// holds the text. Reading a file is deliberately not here: the model may
/// edit that file next, and an edit needs the exact text in front of it.
const PACKED_OUTPUTS: &[(&str, &str)] = &[("Bash", "stdout"), ("Grep", "content")];

/// Tool output longer than this is left alone, so the hook never holds a
/// tool call up for long. Assistants cut tool output far below this anyway.
const MAX_OUTPUT_BYTES: usize = 256 << 10;

/// What the hook did, for callers that report on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing to change. The hook prints nothing.
    Unchanged,
    /// A tool's output was packed.
    Packed { tool: String, aliases: usize },
    /// Aliases in a tool's input were written out in full.
    Expanded { tool: String, count: usize },
}

/// Handles one hook event. Returns the JSON to print, if any, and what was done.
///
/// `state` is where the session's aliases are kept; pass `None` to pack
/// without remembering anything (aliases are then numbered from 1 and cannot
/// be expanded later).
pub fn handle(event: &Value, state: Option<&mut SessionState>) -> (Option<Value>, Outcome) {
    let name = event.get("hook_event_name").and_then(Value::as_str);
    let handled = match name {
        Some("PostToolUse") => after_tool(event, state),
        Some("PreToolUse") => before_tool(event, state),
        _ => None,
    };
    match handled {
        Some((answer, outcome)) => (Some(answer), outcome),
        None => (None, Outcome::Unchanged),
    }
}

fn after_tool(event: &Value, state: Option<&mut SessionState>) -> Option<(Value, Outcome)> {
    let tool = event.get("tool_name")?.as_str()?;
    let field = PACKED_OUTPUTS.iter().find(|(name, _)| *name == tool)?.1;
    let response = event.get("tool_response")?.as_object()?;
    if response.get("isImage").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let text = response.get(field)?.as_str()?;

    let options = PackOptions {
        first_alias: state.as_ref().map_or(1, |s| s.next_alias()),
        max_input_bytes: MAX_OUTPUT_BYTES,
        ..PackOptions::default()
    };
    let packed = pack(text, &options);
    if packed.skipped.is_some() {
        return None;
    }
    let marker = packed
        .text
        .strip_prefix(crate::pack::MAGIC)?
        .chars()
        .next()?;
    if let Some(state) = state {
        state.remember(marker, &packed.aliases);
    }

    let mut replaced: Map<String, Value> = response.clone();
    let aliases = packed.aliases.len();
    replaced.insert(field.to_string(), Value::String(packed.text));
    let answer = json!({
        "hookSpecificOutput": {
            "hookEventName": "PostToolUse",
            "updatedToolOutput": Value::Object(replaced),
        }
    });
    Some((
        answer,
        Outcome::Packed {
            tool: tool.to_string(),
            aliases,
        },
    ))
}

fn before_tool(event: &Value, state: Option<&mut SessionState>) -> Option<(Value, Outcome)> {
    let state = state?;
    if state.is_empty() {
        return None;
    }
    let tool = event.get("tool_name")?.as_str()?;
    let input = event.get("tool_input")?;
    let mut count = 0usize;
    let updated = expand_value(input, state, &mut count);
    if count == 0 {
        return None;
    }
    state.count_expansions(count);
    // No permission decision is given, so the changed input goes through the
    // assistant's normal permission checks like any other input.
    let answer = json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "updatedInput": updated,
        }
    });
    Some((
        answer,
        Outcome::Expanded {
            tool: tool.to_string(),
            count,
        },
    ))
}

fn expand_value(value: &Value, state: &SessionState, count: &mut usize) -> Value {
    match value {
        Value::String(text) => Value::String(expand_text(text, state, count)),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|v| expand_value(v, state, count))
                .collect(),
        ),
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, v)| (key.clone(), expand_value(v, state, count)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Writes out every alias of this session that occurs in `text`.
///
/// Only a marker followed by a number the session really handed out is
/// touched; any other use of the marker character stays as it is. A `;` after
/// the number is dropped only where the packer would have put one: in front
/// of a digit, another `;` or an `=`. So `cd §3; ls` keeps its command
/// separator.
pub fn expand_text(text: &str, state: &SessionState, count: &mut usize) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(|c: char| state.uses_marker(c)) {
        let marker = rest[at..].chars().next().expect("found a character here");
        let after_marker = &rest[at + marker.len_utf8()..];
        let digits = after_marker.bytes().take_while(u8::is_ascii_digit).count();
        let value = after_marker[..digits]
            .parse::<usize>()
            .ok()
            .filter(|_| !after_marker.starts_with('0'))
            .and_then(|number| state.value(marker, number));
        out.push_str(&rest[..at]);
        match value {
            Some(value) => {
                out.push_str(value);
                *count += 1;
                rest = &after_marker[digits..];
                if let Some(after) = rest.strip_prefix(';') {
                    if after.starts_with(|c: char| c.is_ascii_digit() || c == ';' || c == '=') {
                        rest = after;
                    }
                }
            }
            None => {
                out.push(marker);
                rest = after_marker;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::unpack;

    fn listing() -> String {
        (0..40)
            .map(|i| format!("/home/user/project/src/components/widgets/file_{i}.tsx\n"))
            .collect()
    }

    fn bash_event(stdout: &str) -> Value {
        json!({
            "session_id": "abc", "hook_event_name": "PostToolUse", "tool_name": "Bash",
            "tool_input": {"command": "find . -type f"},
            "tool_response": {"stdout": stdout, "stderr": "", "interrupted": false, "isImage": false, "noOutputExpected": false},
        })
    }

    #[test]
    fn packs_shell_output_and_keeps_the_other_fields() {
        let (answer, outcome) = handle(&bash_event(&listing()), None);
        assert_eq!(
            outcome,
            Outcome::Packed {
                tool: "Bash".into(),
                aliases: 1
            }
        );
        let output = &answer.unwrap()["hookSpecificOutput"];
        assert_eq!(output["hookEventName"], "PostToolUse");
        let updated = output["updatedToolOutput"].as_object().unwrap();
        assert_eq!(
            unpack(updated["stdout"].as_str().unwrap()).unwrap(),
            listing()
        );
        assert_eq!(updated["stderr"], "");
        assert_eq!(updated["interrupted"], false);
        assert_eq!(
            updated.keys().collect::<Vec<_>>(),
            [
                "stdout",
                "stderr",
                "interrupted",
                "isImage",
                "noOutputExpected"
            ]
        );
    }

    #[test]
    fn packs_search_results() {
        let content: String = (0..40)
            .map(|i| format!("src/layers/substitute.rs:{i}:    let x = y;\n"))
            .collect();
        let event = json!({
            "hook_event_name": "PostToolUse", "tool_name": "Grep",
            "tool_response": {"mode": "content", "numFiles": 0, "filenames": [], "content": content, "numLines": 40},
        });
        let (answer, outcome) = handle(&event, None);
        assert!(matches!(outcome, Outcome::Packed { .. }));
        let updated = &answer.unwrap()["hookSpecificOutput"]["updatedToolOutput"];
        assert_eq!(
            unpack(updated["content"].as_str().unwrap()).unwrap(),
            content
        );
        assert_eq!(updated["numLines"], 40);
    }

    #[test]
    fn says_nothing_when_there_is_nothing_to_gain_or_nothing_it_knows() {
        let quiet = [
            bash_event("short output\n"),
            bash_event(""),
            json!({"hook_event_name": "PostToolUse", "tool_name": "Read", "tool_response": {"file": {"content": listing()}}}),
            json!({"hook_event_name": "PostToolUse", "tool_name": "Bash", "tool_response": {"stdout": listing(), "isImage": true}}),
            json!({"hook_event_name": "PostToolUse", "tool_name": "Bash", "tool_response": "not an object"}),
            json!({"hook_event_name": "PostToolUse", "tool_name": "Bash"}),
            json!({"hook_event_name": "PostToolUseFailure", "tool_name": "Bash", "error": listing()}),
            json!({"hook_event_name": "SessionStart"}),
            json!({}),
            json!("just a string"),
        ];
        for event in quiet {
            assert_eq!(handle(&event, None), (None, Outcome::Unchanged), "{event}");
        }
    }

    #[test]
    fn numbers_continue_through_a_session_and_copied_aliases_are_written_out() {
        let mut state = SessionState::default();
        let (first, _) = handle(&bash_event(&listing()), Some(&mut state));
        let other: String = (0..40)
            .map(|i| format!("/var/lib/service/cache/objects/entry_{i}\n"))
            .collect();
        let (second, _) = handle(&bash_event(&other), Some(&mut state));
        let text = |v: Option<Value>| {
            v.unwrap()["hookSpecificOutput"]["updatedToolOutput"]["stdout"]
                .as_str()
                .unwrap()
                .to_string()
        };
        assert!(text(first).contains("\n§1=/home/user/project/src/components/widgets\n"));
        assert!(text(second).contains("\n§2=/var/lib/service/cache/objects\n"));

        let event = json!({
            "hook_event_name": "PreToolUse", "tool_name": "Bash",
            "tool_input": {"command": "cat §1/file_3.tsx; wc -l §2/entry_7 # see §9 and § 1", "description": "look at §2"},
        });
        let (answer, outcome) = handle(&event, Some(&mut state));
        assert_eq!(
            outcome,
            Outcome::Expanded {
                tool: "Bash".into(),
                count: 3
            }
        );
        let output = &answer.unwrap()["hookSpecificOutput"];
        assert!(output.get("permissionDecision").is_none());
        assert_eq!(
            output["updatedInput"]["command"],
            "cat /home/user/project/src/components/widgets/file_3.tsx; wc -l /var/lib/service/cache/objects/entry_7 # see §9 and § 1"
        );
        assert_eq!(
            output["updatedInput"]["description"],
            "look at /var/lib/service/cache/objects"
        );
    }

    #[test]
    fn input_without_known_aliases_is_left_alone() {
        let mut state = SessionState::default();
        let event = json!({"hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_input": {"command": "echo §1"}});
        assert_eq!(handle(&event, Some(&mut state)).1, Outcome::Unchanged);
        handle(&bash_event(&listing()), Some(&mut state));
        let event = json!({"hook_event_name": "PreToolUse", "tool_name": "Write", "tool_input": {"content": "see §12 and ¶1", "n": 3}});
        assert_eq!(handle(&event, Some(&mut state)), (None, Outcome::Unchanged));
        assert_eq!(handle(&event, None), (None, Outcome::Unchanged));
    }

    #[test]
    fn a_semicolon_is_dropped_only_where_the_packer_put_one() {
        let mut state = SessionState::default();
        handle(&bash_event(&listing()), Some(&mut state));
        let value = "/home/user/project/src/components/widgets";
        let mut count = 0;
        assert_eq!(
            expand_text("cd §1; ls", &state, &mut count),
            format!("cd {value}; ls")
        );
        assert_eq!(
            expand_text("§1;9 §1;; §1;", &state, &mut count),
            format!("{value}9 {value}; {value};")
        );
        assert_eq!(
            expand_text("§01 §1x §", &state, &mut count),
            format!("§01 {value}x §")
        );
        assert_eq!(count, 5);
    }
}
