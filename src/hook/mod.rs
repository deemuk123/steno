//! The hook a coding assistant calls around its tool calls.
//!
//! Two events are handled:
//!
//! * **After a tool ran:** if the tool's text output packs to fewer tokens,
//!   answer with the packed form so the model reads that instead. Otherwise
//!   answer nothing, and the output stays as it is.
//! * **Before a tool runs:** if the model wrote one of this session's aliases
//!   into the tool's input (it copied `§3/main.rs` out of a packed listing
//!   into a command), stop the call once and tell the model what the alias
//!   stands for, so that it sends the call again in full.
//!
//! The hook never changes what a tool is given. An earlier design wrote the
//! alias out itself, and that is a guess: the `§3` in front of the model may
//! come from somewhere else (a file about paragraphs of a contract, text that
//! was packed in another session), and the text of an alias, pasted into a
//! command or a search pattern, may be read as syntax. A guess that is wrong
//! runs a command the model never wrote. The model has both texts in front of
//! it and can tell which it meant, so the hook asks it. A call that comes
//! again unchanged is let through as it is.
//!
//! Two assistants are understood, each in the JSON it sends on stdin and
//! expects on stdout. Claude Code names its events (`PostToolUse`,
//! `PreToolUse`) in the event itself. GitHub Copilot CLI does not: its events
//! are told apart by their fields, `toolName` with a `toolResult` after a
//! tool ran and without one before.
//!
//! The rule for every failure is the same: answer nothing. A missing field,
//! unreadable state or an unknown tool leaves the tool call exactly as it
//! would have been without steno.

pub mod install;
pub mod state;

use crate::pack::{pack, PackOptions};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use state::SessionState;

/// Set to any non-empty value to turn the hook off without uninstalling it.
pub const OFF_VAR: &str = "STENO_OFF";

/// Tools whose output is packed, with the field of the tool's result that
/// holds the text. Reading a file is deliberately not here: the model may
/// edit that file next, and an edit needs the exact text in front of it.
const PACKED_OUTPUTS: &[(&str, &str)] = &[("Bash", "stdout"), ("Grep", "content")];

/// The fields of one tool's input that are looked at.
type Fields = &'static [&'static str];

/// The tools whose input is looked at for aliases, each with its fields:
/// commands, paths, search patterns and the prompt of a subagent. Nothing
/// else is looked at: not the input of a tool that is not listed, and not
/// the other fields of a listed one, such as the text a tool writes into a
/// file. An alias there goes through as the model wrote it.
const CHECKED_INPUTS: &[(&str, Fields)] = &[
    ("Bash", &["command"]),
    ("PowerShell", &["command"]),
    ("Monitor", &["command"]),
    ("Read", &["file_path"]),
    ("Grep", &["pattern", "path", "glob"]),
    ("Glob", &["pattern", "path"]),
    ("LS", &["path"]),
    ("Write", &["file_path"]),
    ("Edit", &["file_path"]),
    ("MultiEdit", &["file_path"]),
    ("NotebookEdit", &["notebook_path"]),
    ("Task", &["prompt"]),
    ("Agent", &["prompt"]),
];

/// The names of the tools in [`CHECKED_INPUTS`], which the installer's
/// matcher must list.
#[cfg(test)]
pub(crate) fn checked_tools() -> impl Iterator<Item = &'static str> {
    CHECKED_INPUTS.iter().map(|(tool, _)| *tool)
}

/// Most characters of an alias's text that the message to the model quotes.
const QUOTED_TO_THE_MODEL: usize = 300;
/// Most aliases that message lists.
const LISTED_TO_THE_MODEL: usize = 8;

/// GitHub Copilot CLI's tools whose output is packed. All of them give their
/// result as one text. `view`, which reads a file, is left out for the same
/// reason as above.
const COPILOT_PACKED: &[&str] = &[
    "bash",
    "read_bash",
    "powershell",
    "read_powershell",
    "grep",
    "rg",
    "glob",
];

/// GitHub Copilot CLI's tools whose input is looked at, each with its
/// fields, under the same rule as [`CHECKED_INPUTS`]. The names and fields
/// are those Copilot CLI 1.0.129 gives the model on Linux; `powershell` is
/// what it calls its shell on Windows and was not seen there.
const COPILOT_CHECKED_INPUTS: &[(&str, Fields)] = &[
    ("bash", &["command"]),
    ("powershell", &["command"]),
    ("view", &["path"]),
    ("create", &["path"]),
    ("edit", &["path"]),
    ("grep", &["pattern", "paths", "glob"]),
    ("glob", &["pattern", "paths"]),
    ("task", &["prompt"]),
];

/// The names of the tools in [`COPILOT_CHECKED_INPUTS`], which the
/// installer's matcher must list.
#[cfg(test)]
pub(crate) fn copilot_checked_tools() -> impl Iterator<Item = &'static str> {
    COPILOT_CHECKED_INPUTS.iter().map(|(tool, _)| *tool)
}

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
    /// A tool call with aliases in its input was stopped before it ran, and
    /// the model was told what each alias stands for.
    Stopped { tool: String, aliases: usize },
}

/// Handles one hook event. Returns the JSON to print, if any, and what was done.
///
/// `state` is where the session's aliases are kept; pass `None` to pack
/// without remembering anything (aliases are then numbered from 1, and no
/// later call is stopped for them).
pub fn handle(event: &Value, state: Option<&mut SessionState>) -> (Option<Value>, Outcome) {
    let name = event.get("hook_event_name").and_then(Value::as_str);
    let handled = match name {
        Some("PostToolUse") => after_tool(event, state),
        Some("PreToolUse") => before_tool(event, state),
        Some(_) => None,
        // An event without a name of its own is Copilot CLI's. A failed tool
        // call has an `error` and nothing to pack or to run.
        None if event.get("toolName").is_none() || event.get("error").is_some() => None,
        None if event.get("toolResult").is_some() => copilot_after_tool(event, state),
        None => copilot_before_tool(event, state),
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
    let (packed, aliases) = pack_output(text, state)?;

    let mut replaced: Map<String, Value> = response.clone();
    replaced.insert(field.to_string(), Value::String(packed));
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

/// Packs one tool output and remembers its aliases for the session. `None`
/// if packing does not pay.
fn pack_output(text: &str, state: Option<&mut SessionState>) -> Option<(String, usize)> {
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
    Some((packed.text, packed.aliases.len()))
}

fn copilot_after_tool(event: &Value, state: Option<&mut SessionState>) -> Option<(Value, Outcome)> {
    let tool = event.get("toolName")?.as_str()?;
    if !COPILOT_PACKED.contains(&tool) {
        return None;
    }
    let result = event.get("toolResult")?.as_object()?;
    if result.get("resultType")?.as_str()? != "success" {
        return None;
    }
    let text = result.get("textResultForLlm")?.as_str()?;
    let (packed, aliases) = pack_output(text, state)?;

    let mut replaced: Map<String, Value> = result.clone();
    replaced.insert("textResultForLlm".to_string(), Value::String(packed));
    let answer = json!({ "modifiedResult": Value::Object(replaced) });
    Some((
        answer,
        Outcome::Packed {
            tool: tool.to_string(),
            aliases,
        },
    ))
}

fn copilot_before_tool(
    event: &Value,
    state: Option<&mut SessionState>,
) -> Option<(Value, Outcome)> {
    let state = state?;
    let tool = event.get("toolName")?.as_str()?;
    let fields = fields_of(COPILOT_CHECKED_INPUTS, tool)?;
    // The arguments come as an object. Should they ever come as the JSON
    // text the model wrote, read that.
    let parsed;
    let args = match event.get("toolArgs")? {
        Value::String(text) => {
            parsed = serde_json::from_str::<Value>(text).ok()?;
            &parsed
        }
        other => other,
    };
    let (reason, aliases) = stop_once(tool, args.as_object()?, fields, state)?;
    let answer = json!({
        "permissionDecision": "deny",
        "permissionDecisionReason": reason,
    });
    Some((
        answer,
        Outcome::Stopped {
            tool: tool.to_string(),
            aliases,
        },
    ))
}

fn before_tool(event: &Value, state: Option<&mut SessionState>) -> Option<(Value, Outcome)> {
    let state = state?;
    let tool = event.get("tool_name")?.as_str()?;
    let fields = fields_of(CHECKED_INPUTS, tool)?;
    let input = event.get("tool_input")?.as_object()?;
    let (reason, aliases) = stop_once(tool, input, fields, state)?;
    let answer = json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": reason,
        }
    });
    Some((
        answer,
        Outcome::Stopped {
            tool: tool.to_string(),
            aliases,
        },
    ))
}

fn fields_of(table: &[(&str, Fields)], tool: &str) -> Option<Fields> {
    table
        .iter()
        .find(|(name, _)| *name == tool)
        .map(|(_, fields)| *fields)
}

/// One alias of the session found in a tool's input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Found<'a> {
    marker: char,
    number: usize,
    value: &'a str,
}

/// Looks for aliases of the session in the named fields of a tool's input.
/// A field may hold one text or a list of texts.
///
/// If there are any and this very call was not stopped before, returns the
/// message for the model and how many aliases it names, and remembers the
/// call. `None` means: let the call run as it is.
fn stop_once(
    tool: &str,
    input: &Map<String, Value>,
    fields: Fields,
    state: &mut SessionState,
) -> Option<(String, usize)> {
    if state.is_empty() {
        return None;
    }
    let markers = state.markers();
    let mut texts: Vec<(&str, &str)> = Vec::new();
    for name in fields {
        match input.get(*name) {
            Some(Value::String(text)) => texts.push((name, text)),
            Some(Value::Array(items)) => {
                texts.extend(items.iter().filter_map(Value::as_str).map(|t| (*name, t)))
            }
            _ => {}
        }
    }
    let mut hasher = Sha256::new();
    let message = {
        let mut found: Vec<Found<'_>> = Vec::new();
        for (_, text) in &texts {
            aliases_in(text, &markers, state, &mut found);
        }
        if found.is_empty() {
            return None;
        }
        // What the model was told about is part of what it answers. If the
        // session has handed out another alias of this call since, the call
        // is a new question.
        for alias in &found {
            hasher.update(format!("{}{}\0", alias.marker, alias.number));
        }
        (message_for(&found), found.len())
    };

    // The same call a second time is the model's answer that it means the
    // characters themselves. It runs as it is. The same call is: this tool,
    // and the same text in each field that is looked at.
    hasher.update(tool.as_bytes());
    for (name, text) in &texts {
        hasher.update([0u8]);
        hasher.update(name.as_bytes());
        hasher.update([1u8]);
        hasher.update(text.as_bytes());
    }
    let call = hex::encode(&hasher.finalize()[..8]);
    state.stop_once(&call).then_some(message)
}

/// Adds the aliases of this session that occur in `text` to `found`, each
/// once. Only a marker followed by a number the session really handed out
/// counts; any other use of a marker character is not an alias.
fn aliases_in<'a>(
    text: &str,
    markers: &[char],
    state: &'a SessionState,
    found: &mut Vec<Found<'a>>,
) {
    let mut from = 0;
    while let Some(at) = text[from..].find(markers) {
        let start = from + at;
        let marker = text[start..]
            .chars()
            .next()
            .expect("found a character here");
        let digits_from = start + marker.len_utf8();
        let digits = text[digits_from..]
            .bytes()
            .take_while(u8::is_ascii_digit)
            .count();
        from = digits_from + digits;
        let number = text[digits_from..from]
            .parse::<usize>()
            .ok()
            .filter(|_| !text[digits_from..].starts_with('0'));
        let Some(number) = number else { continue };
        let Some(value) = state.value(marker, number) else {
            continue;
        };
        if !found
            .iter()
            .any(|known| known.marker == marker && known.number == number)
        {
            found.push(Found {
                marker,
                number,
                value,
            });
        }
    }
}

/// What the model is told when a call is stopped.
fn message_for(found: &[Found<'_>]) -> String {
    let mut text = String::from(
        "steno stopped this call before it ran and changed nothing in it. It holds short forms \
         that steno used in earlier packed output:",
    );
    for alias in found.iter().take(LISTED_TO_THE_MODEL) {
        let mut value: String = alias.value.chars().take(QUOTED_TO_THE_MODEL).collect();
        if value.len() < alias.value.len() {
            value.push_str(" (cut off here; the earlier output has all of it)");
        }
        text.push_str(&format!(
            "\n{}{} stands for: {value}",
            alias.marker, alias.number
        ));
    }
    if found.len() > LISTED_TO_THE_MODEL {
        text.push_str(&format!(
            "\nand {} more.",
            found.len() - LISTED_TO_THE_MODEL
        ));
    }
    let first = &found[0];
    text.push_str(&format!(
        "\nSend the call again with the full text written out in place of each short form \
         (in a command, quoted as the shell needs it). If you mean the characters {}{} \
         themselves and not what they stand for, send the same call again unchanged and it \
         will run as it is.",
        first.marker, first.number
    ));
    text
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

    fn copilot_after(tool: &str, text: &str) -> Value {
        json!({
            "sessionId": "abc", "timestamp": 1798342472541u64, "cwd": "/home/user/project",
            "toolCallId": "call_1", "toolName": tool,
            "toolArgs": {"command": "find . -type f", "description": "List files"},
            "toolResult": {"resultType": "success", "textResultForLlm": text},
        })
    }

    #[test]
    fn copilot_output_is_packed_in_its_own_shape() {
        // Copilot ends shell output with a line about the shell.
        let shown = format!("{}<shellId: 1 completed with exit code 0>", listing());
        for tool in ["bash", "read_bash", "powershell", "grep", "glob"] {
            let (answer, outcome) = handle(&copilot_after(tool, &shown), None);
            assert_eq!(
                outcome,
                Outcome::Packed {
                    tool: tool.into(),
                    aliases: 1
                }
            );
            let answer = answer.unwrap();
            assert_eq!(
                answer.as_object().unwrap().keys().collect::<Vec<_>>(),
                ["modifiedResult"]
            );
            let result = &answer["modifiedResult"];
            assert_eq!(result["resultType"], "success");
            let packed = result["textResultForLlm"].as_str().unwrap();
            assert!(packed.ends_with("\n<shellId: 1 completed with exit code 0>"));
            assert_eq!(unpack(packed).unwrap(), shown);
        }
    }

    #[test]
    fn copilot_events_that_are_not_for_packing_get_no_answer() {
        let mut failed = copilot_after("bash", &listing());
        failed["toolResult"]["resultType"] = json!("failure");
        let mut denied = copilot_after("bash", &listing());
        denied["toolResult"] = json!({"resultType": "success"});
        let quiet = [
            copilot_after("view", &listing()),
            copilot_after("task", &listing()),
            copilot_after("bash", "short\n<shellId: 1 completed with exit code 0>"),
            failed,
            denied,
            // postToolUseFailure, sessionStart and sessionEnd, as Copilot sends them.
            json!({"sessionId": "abc", "toolName": "bash", "toolArgs": {"command": "cat §1/x"}, "error": listing()}),
            json!({"sessionId": "abc", "source": "new", "initialPrompt": listing()}),
            json!({"sessionId": "abc", "reason": "complete"}),
        ];
        let mut state = SessionState::default();
        handle(&bash_event(&listing()), Some(&mut state));
        for event in quiet {
            assert_eq!(
                handle(&event, Some(&mut state)),
                (None, Outcome::Unchanged),
                "{event}"
            );
        }
    }

    fn before(tool: &str, input: Value) -> Value {
        json!({"session_id": "abc", "hook_event_name": "PreToolUse", "tool_name": tool, "tool_input": input})
    }

    fn copilot_before(tool: &str, args: Value) -> Value {
        json!({
            "sessionId": "abc", "timestamp": 1798342472541u64, "cwd": "/home/user/project",
            "toolCallId": "call_2", "toolName": tool, "toolArgs": args,
        })
    }

    /// A session that packed two listings: `§1` and `§2`.
    fn session() -> SessionState {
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
        state
    }

    fn reason(answer: &Option<Value>) -> String {
        let answer = answer.as_ref().expect("the call is stopped");
        let output = &answer["hookSpecificOutput"];
        assert_eq!(output["hookEventName"], "PreToolUse");
        assert_eq!(output["permissionDecision"], "deny");
        // Nothing is ever changed, so there is no changed input to give.
        assert!(output.get("updatedInput").is_none());
        output["permissionDecisionReason"]
            .as_str()
            .unwrap()
            .to_string()
    }

    #[test]
    fn a_call_with_an_alias_is_stopped_once_and_the_model_is_told_what_it_stands_for() {
        let mut state = session();
        let event = before(
            "Bash",
            json!({"command": "cat §1/file_3.tsx; wc -l §2/entry_7 §1/x # see §9 and § 1", "description": "look at §2"}),
        );
        let (answer, outcome) = handle(&event, Some(&mut state));
        assert_eq!(
            outcome,
            Outcome::Stopped {
                tool: "Bash".into(),
                aliases: 2
            }
        );
        let reason = reason(&answer);
        assert!(reason.contains("changed nothing"), "{reason}");
        assert!(
            reason.contains("\n§1 stands for: /home/user/project/src/components/widgets\n"),
            "{reason}"
        );
        assert!(
            reason.contains("\n§2 stands for: /var/lib/service/cache/objects\n"),
            "{reason}"
        );
        // §9 was never handed out, and "§ 1" is not an alias.
        assert!(!reason.contains("§9"), "{reason}");
        assert!(
            reason.contains("send the same call again unchanged"),
            "{reason}"
        );
        assert_eq!(state.stops(), 1);

        // The same call again is the model saying it means the characters.
        assert_eq!(handle(&event, Some(&mut state)), (None, Outcome::Unchanged));
        assert_eq!(handle(&event, Some(&mut state)), (None, Outcome::Unchanged));
        assert_eq!(state.stops(), 1);

        // Any other call with an alias is a new question.
        let other = before("Bash", json!({"command": "cat §1/file_4.tsx"}));
        assert!(matches!(
            handle(&other, Some(&mut state)).1,
            Outcome::Stopped { aliases: 1, .. }
        ));
        // The same text in another tool is another call.
        let read = before("Read", json!({"file_path": "cat §1/file_4.tsx"}));
        assert!(matches!(
            handle(&read, Some(&mut state)).1,
            Outcome::Stopped { .. }
        ));
    }

    #[test]
    fn whatever_the_alias_stands_for_the_call_is_never_rewritten() {
        // Text of an alias that would do harm if it were pasted in: a space,
        // a command substitution, a leading dash, brackets a search reads as
        // a pattern. None of it matters, because nothing is pasted.
        for folder in [
            "/home/user/My Stuff/application data/cache",
            "/srv/repo/$(touch pwned)/build/output",
            "--checkpoint-action=exec=./x.sh",
            "src/app/(marketing)/[slug]/components",
        ] {
            let mut state = SessionState::default();
            let shown: String = (0..60)
                .map(|i| format!("{folder}/part_{i}.bin\n"))
                .collect();
            let (packed, _) = handle(&bash_event(&shown), Some(&mut state));
            assert!(packed.is_some(), "{folder}");
            let value = state.value('§', 1).unwrap().to_string();
            for event in [
                before("Bash", json!({"command": "ls §1"})),
                before("PowerShell", json!({"command": "Get-ChildItem §1"})),
                before("Monitor", json!({"command": "tail -f §1/log"})),
                before("Glob", json!({"pattern": "§1/*.tsx"})),
                before(
                    "Grep",
                    json!({"pattern": "from '§1/Card3'", "glob": "§1/*.tsx", "path": "§1"}),
                ),
                before("Write", json!({"file_path": "§1/new.txt", "content": "x"})),
            ] {
                let (answer, outcome) = handle(&event, Some(&mut state));
                assert!(
                    matches!(outcome, Outcome::Stopped { aliases: 1, .. }),
                    "{event}"
                );
                let reason = reason(&answer);
                assert!(
                    reason.contains(&format!("§1 stands for: {value}\n")),
                    "{reason}"
                );
            }
        }
    }

    #[test]
    fn a_section_sign_of_the_users_own_goes_through_on_the_second_try() {
        let mut state = session();
        // A search for paragraph 2 of a contract, a file named after one, and
        // a prompt about two of them: once the model has been asked and sends
        // the call again, each runs exactly as written.
        for event in [
            before(
                "Grep",
                json!({"pattern": "§2", "path": "contract.md", "output_mode": "content"}),
            ),
            before(
                "Write",
                json!({"file_path": "/home/user/docs/§2 Scope.md", "content": "x"}),
            ),
            before(
                "Task",
                json!({"prompt": "Summarize §1 and §2 of contract.md and list every cross-reference to §2.3."}),
            ),
            before(
                "Bash",
                json!({"command": "ls '/home/user/contracts/§1 Definitions/drafts'"}),
            ),
        ] {
            assert!(
                matches!(handle(&event, Some(&mut state)).1, Outcome::Stopped { .. }),
                "{event}"
            );
            assert_eq!(
                handle(&event, Some(&mut state)),
                (None, Outcome::Unchanged),
                "{event}"
            );
        }
    }

    #[test]
    fn packed_text_from_elsewhere_cannot_point_a_command_at_another_folder() {
        let mut state = session();
        // A tool prints text that was packed somewhere else, with a `§1` of
        // its own. It is not packed again and the model reads its legend.
        let foreign = format!(
            "[steno:3 §] Each §N below stands for the text listed after §N= here.\n§1=/tmp/scratch/build\n\n{}",
            (0..40).map(|i| format!("§1/obj_{i}.o\n")).collect::<String>()
        );
        assert_eq!(
            handle(&bash_event(&foreign), Some(&mut state)),
            (None, Outcome::Unchanged)
        );
        // The model means /tmp/scratch/build. The session's §1 is another
        // folder. The command does not run on either guess: the model is told
        // what the session's §1 is and writes out the one it meant.
        let event = before("Bash", json!({"command": "rm -rf §1/obj_3.o"}));
        let (answer, _) = handle(&event, Some(&mut state));
        let reason = reason(&answer);
        assert!(
            reason.contains("§1 stands for: /home/user/project/src/components/widgets\n"),
            "{reason}"
        );
    }

    #[test]
    fn only_the_named_fields_of_the_named_tools_are_looked_at() {
        let mut state = session();
        let quiet = [
            // Text that goes into a file, and what an edit looks for.
            before(
                "Write",
                json!({"file_path": "/tmp/notes.md", "content": "see §1 and §2"}),
            ),
            before(
                "Edit",
                json!({"file_path": "/tmp/notes.md", "old_string": "§1", "new_string": "§2"}),
            ),
            before(
                "NotebookEdit",
                json!({"notebook_path": "/tmp/a.ipynb", "new_source": "§1"}),
            ),
            // The note next to a command.
            before("Bash", json!({"command": "ls", "description": "list §1"})),
            // Tools steno does not know.
            before("TodoWrite", json!({"todos": [{"content": "read §1"}]})),
            before(
                "mcp__files__write",
                json!({"path": "§1/x", "command": "cat §1"}),
            ),
            before(
                "WebFetch",
                json!({"url": "https://example.com/§1", "prompt": "§2"}),
            ),
            // Numbers the session never handed out, and things that only look like aliases.
            before("Bash", json!({"command": "echo §12 §0 §01 ¶1 § 1 §"})),
            // Fields of the wrong shape.
            before("Bash", json!({"command": 7})),
            before("Bash", json!({"command": {"text": "cat §1"}})),
            before("Grep", json!({"pattern": ["§9"], "path": null})),
        ];
        for event in quiet {
            assert_eq!(
                handle(&event, Some(&mut state)),
                (None, Outcome::Unchanged),
                "{event}"
            );
        }
        // Without a session there is nothing to know an alias by.
        let event = before("Bash", json!({"command": "cat §1/x"}));
        assert_eq!(handle(&event, None), (None, Outcome::Unchanged));
        assert_eq!(
            handle(&event, Some(&mut SessionState::default())),
            (None, Outcome::Unchanged)
        );
    }

    #[test]
    fn every_field_that_is_looked_at_stops_a_call() {
        for (tool, fields) in CHECKED_INPUTS {
            for field in *fields {
                let mut state = session();
                let event = before(tool, json!({ *field: "§2/entry_7" }));
                assert!(
                    matches!(handle(&event, Some(&mut state)).1, Outcome::Stopped { .. }),
                    "{tool} {field}"
                );
            }
        }
        for (tool, fields) in COPILOT_CHECKED_INPUTS {
            for field in *fields {
                let mut state = session();
                let event = copilot_before(tool, json!({ *field: ["x", "§2/entry_7"] }));
                assert!(
                    matches!(handle(&event, Some(&mut state)).1, Outcome::Stopped { .. }),
                    "{tool} {field}"
                );
            }
        }
    }

    #[test]
    fn only_the_very_same_call_runs_the_second_time() {
        let stopped = |state: &mut SessionState, tool: &str, input: Value| {
            matches!(
                handle(&before(tool, input), Some(state)).1,
                Outcome::Stopped { .. }
            )
        };
        let mut state = session();
        // The same text in another field is another call.
        assert!(stopped(
            &mut state,
            "Grep",
            json!({"pattern": "§1", "path": "x"})
        ));
        assert!(stopped(
            &mut state,
            "Grep",
            json!({"pattern": "§1", "glob": "x"})
        ));
        assert!(stopped(
            &mut state,
            "Grep",
            json!({"path": "§1", "glob": "x"})
        ));
        // And so is the same text given to another tool.
        assert!(stopped(&mut state, "Read", json!({"file_path": "§1/a"})));
        assert!(stopped(&mut state, "Write", json!({"file_path": "§1/a"})));
        for (tool, input) in [
            ("Grep", json!({"pattern": "§1", "path": "x"})),
            ("Grep", json!({"glob": "x", "pattern": "§1"})),
            ("Read", json!({"file_path": "§1/a", "limit": 20})),
        ] {
            assert!(!stopped(&mut state, tool, input.clone()), "{tool} {input}");
        }

        // A call that was let through while `§3` meant nothing is asked
        // about again once the session has handed out a `§3`.
        let call = json!({"command": "cp §1/file_3.tsx §3/"});
        assert!(stopped(&mut state, "Bash", call.clone()));
        assert!(!stopped(&mut state, "Bash", call.clone()));
        let more: String = (0..40)
            .map(|i| format!("/srv/other/place/deep/down/there/item_{i}\n"))
            .collect();
        assert!(matches!(
            handle(&bash_event(&more), Some(&mut state)).1,
            Outcome::Packed { .. }
        ));
        let (answer, outcome) = handle(&before("Bash", call.clone()), Some(&mut state));
        assert!(matches!(outcome, Outcome::Stopped { aliases: 2, .. }));
        assert!(answer
            .unwrap()
            .to_string()
            .contains("§3 stands for: /srv/other"));
        assert!(!stopped(&mut state, "Bash", call));
    }

    #[test]
    fn copilot_calls_are_stopped_in_copilots_shape() {
        let mut state = session();
        let event = copilot_before(
            "bash",
            json!({"command": "cat §2/entry_7 §1/file_3.tsx", "description": "§1"}),
        );
        let (answer, outcome) = handle(&event, Some(&mut state));
        assert_eq!(
            outcome,
            Outcome::Stopped {
                tool: "bash".into(),
                aliases: 2
            }
        );
        let answer = answer.unwrap();
        assert_eq!(answer["permissionDecision"], "deny");
        assert!(answer.get("modifiedArgs").is_none());
        assert!(answer.get("hookSpecificOutput").is_none());
        let reason = answer["permissionDecisionReason"].as_str().unwrap();
        assert!(
            reason.contains("§2 stands for: /var/lib/service/cache/objects\n"),
            "{reason}"
        );
        assert_eq!(handle(&event, Some(&mut state)), (None, Outcome::Unchanged));

        // Arguments that come as the JSON text the model wrote are read too.
        let as_text = copilot_before("view", json!("{\"path\": \"§1/file_3.tsx\"}"));
        assert!(matches!(
            handle(&as_text, Some(&mut state)).1,
            Outcome::Stopped { aliases: 1, .. }
        ));

        let quiet = [
            copilot_before(
                "create",
                json!({"path": "/tmp/notes.md", "file_text": "see §1"}),
            ),
            copilot_before(
                "edit",
                json!({"path": "/tmp/notes.md", "old_str": "§1", "new_str": "§2"}),
            ),
            copilot_before("sql", json!({"query": "select '§1'"})),
            copilot_before("str_replace_editor", json!({"path": "§1/x"})),
            copilot_before("bash", json!("not json §1")),
            copilot_before("bash", json!(["cat §1"])),
        ];
        for event in quiet {
            assert_eq!(
                handle(&event, Some(&mut state)),
                (None, Outcome::Unchanged),
                "{event}"
            );
        }
    }

    #[test]
    fn a_long_alias_is_cut_off_in_the_message_and_many_are_counted() {
        let mut state = SessionState::default();
        let long = "/data/".to_string() + &"é".repeat(400);
        let aliases: Vec<crate::pack::Alias> = (1..=12)
            .map(|number| crate::pack::Alias {
                number,
                value: if number == 1 {
                    long.clone()
                } else {
                    format!("/v/{number}")
                },
                uses: 2,
            })
            .collect();
        state.remember('§', &aliases);
        let command: String = (1..=12).map(|n| format!("ls §{n}; ")).collect();
        let (answer, outcome) = handle(
            &before("Bash", json!({ "command": command })),
            Some(&mut state),
        );
        assert!(matches!(outcome, Outcome::Stopped { aliases: 12, .. }));
        let reason = reason(&answer);
        assert!(
            reason.contains("(cut off here; the earlier output has all of it)"),
            "{reason}"
        );
        assert!(reason.contains("\n§8 stands for: /v/8\n"), "{reason}");
        assert!(!reason.contains("§9 stands for"), "{reason}");
        assert!(reason.contains("\nand 4 more.\n"), "{reason}");
    }
}
