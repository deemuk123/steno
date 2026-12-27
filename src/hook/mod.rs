//! The hook a coding assistant calls around its tool calls.
//!
//! Two events are handled:
//!
//! * **After a tool ran:** if the tool's text output packs to fewer tokens,
//!   answer with the packed form so the model reads that instead. Otherwise
//!   answer nothing, and the output stays as it is.
//! * **Before a tool runs:** if the model wrote one of this session's aliases
//!   into the tool's input (it copied `§3/main.rs` out of a packed listing
//!   into a command), put the full text back.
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
//!
//! There is one case in which the hook stops a tool call instead: a command
//! with an alias whose text a shell would not read as plain text. Writing it
//! out would change what the command does, and leaving it in would run a
//! command the model did not mean. The model is told why and sends the
//! command again in full.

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

/// How a tool reads one field of its input. This decides how an alias in
/// that field may be written out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Field {
    /// A path, a search pattern or a prompt. The alias's text goes in as it is.
    Plain,
    /// A command line for a POSIX shell.
    Shell,
    /// A command line for PowerShell.
    PowerShell,
}

/// The fields of one tool's input in which aliases are written out.
type Fields = &'static [(&'static str, Field)];

/// The tools whose input is looked at, each with its fields. Nothing else is
/// ever touched: not the input of a tool that is not listed (steno cannot
/// know what such a tool does with its text), and not the other fields of a
/// listed one. In particular the text a tool writes into a file, or searches
/// a file for, is never changed: a `§1` in it may be the user's own, and
/// writing it out would silently put something else into their file.
const EXPANDED_INPUTS: &[(&str, Fields)] = &[
    ("Bash", &[("command", Field::Shell)]),
    ("PowerShell", &[("command", Field::PowerShell)]),
    ("Read", &[("file_path", Field::Plain)]),
    (
        "Grep",
        &[
            ("pattern", Field::Plain),
            ("path", Field::Plain),
            ("glob", Field::Plain),
        ],
    ),
    ("Glob", &[("pattern", Field::Plain), ("path", Field::Plain)]),
    ("LS", &[("path", Field::Plain)]),
    ("Write", &[("file_path", Field::Plain)]),
    ("Edit", &[("file_path", Field::Plain)]),
    ("MultiEdit", &[("file_path", Field::Plain)]),
    ("NotebookEdit", &[("notebook_path", Field::Plain)]),
    ("Task", &[("prompt", Field::Plain)]),
    ("Agent", &[("prompt", Field::Plain)]),
];

/// The names of the tools in [`EXPANDED_INPUTS`], which the installer's
/// matcher must list.
#[cfg(test)]
pub(crate) fn expanded_tools() -> impl Iterator<Item = &'static str> {
    EXPANDED_INPUTS.iter().map(|(tool, _)| *tool)
}

/// Most characters of an alias's text that a refusal quotes back.
const QUOTED_IN_REFUSAL: usize = 300;
/// Most aliases a refusal lists.
const LISTED_IN_REFUSAL: usize = 5;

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
/// fields, under the same rule as [`EXPANDED_INPUTS`]. The names and fields
/// are those Copilot CLI 1.0.129 gives the model on Linux; `powershell` is
/// what it calls its shell on Windows and was not seen there.
const COPILOT_EXPANDED_INPUTS: &[(&str, Fields)] = &[
    ("bash", &[("command", Field::Shell)]),
    ("powershell", &[("command", Field::PowerShell)]),
    ("view", &[("path", Field::Plain)]),
    ("create", &[("path", Field::Plain)]),
    ("edit", &[("path", Field::Plain)]),
    (
        "grep",
        &[
            ("pattern", Field::Plain),
            ("paths", Field::Plain),
            ("glob", Field::Plain),
        ],
    ),
    (
        "glob",
        &[("pattern", Field::Plain), ("paths", Field::Plain)],
    ),
    ("task", &[("prompt", Field::Plain)]),
];

/// The names of the tools in [`COPILOT_EXPANDED_INPUTS`], which the
/// installer's matcher must list.
#[cfg(test)]
pub(crate) fn copilot_expanded_tools() -> impl Iterator<Item = &'static str> {
    COPILOT_EXPANDED_INPUTS.iter().map(|(tool, _)| *tool)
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
    /// Aliases in a tool's input were written out in full.
    Expanded { tool: String, count: usize },
    /// A command was stopped before it ran, with the reason given to the
    /// model: an alias in it could not be written out safely.
    Refused { tool: String, aliases: usize },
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
    if state.is_empty() {
        return None;
    }
    let tool = event.get("toolName")?.as_str()?;
    let fields = fields_of(COPILOT_EXPANDED_INPUTS, tool)?;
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
    match expand_input(args.as_object()?, fields, state) {
        Expanded::Nothing => None,
        Expanded::Refused { reason, aliases } => {
            let answer = json!({
                "permissionDecision": "deny",
                "permissionDecisionReason": reason,
            });
            Some((
                answer,
                Outcome::Refused {
                    tool: tool.to_string(),
                    aliases,
                },
            ))
        }
        Expanded::Changed { input, count } => {
            state.count_expansions(count);
            // No permission decision here either: Copilot asks about the
            // changed call as it would about any other.
            let answer = json!({ "modifiedArgs": Value::Object(input) });
            Some((
                answer,
                Outcome::Expanded {
                    tool: tool.to_string(),
                    count,
                },
            ))
        }
    }
}

fn before_tool(event: &Value, state: Option<&mut SessionState>) -> Option<(Value, Outcome)> {
    let state = state?;
    if state.is_empty() {
        return None;
    }
    let tool = event.get("tool_name")?.as_str()?;
    let fields = fields_of(EXPANDED_INPUTS, tool)?;
    let input = event.get("tool_input")?.as_object()?;
    match expand_input(input, fields, state) {
        Expanded::Nothing => None,
        Expanded::Refused { reason, aliases } => {
            let answer = json!({
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": "deny",
                    "permissionDecisionReason": reason,
                }
            });
            Some((
                answer,
                Outcome::Refused {
                    tool: tool.to_string(),
                    aliases,
                },
            ))
        }
        Expanded::Changed { input, count } => {
            state.count_expansions(count);
            // No permission decision is given, so the changed input goes
            // through the assistant's normal permission checks like any other.
            let answer = json!({
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "updatedInput": Value::Object(input),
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
    }
}

fn fields_of(table: &[(&str, Fields)], tool: &str) -> Option<Fields> {
    table
        .iter()
        .find(|(name, _)| *name == tool)
        .map(|(_, fields)| *fields)
}

/// What writing out the aliases in a tool's input came to.
enum Expanded {
    /// No alias of the session in any field that is looked at.
    Nothing,
    /// The input with its aliases written out, and how many there were.
    Changed {
        input: Map<String, Value>,
        count: usize,
    },
    /// A command with an alias that cannot be written out safely.
    Refused { reason: String, aliases: usize },
}

/// Writes out the aliases in the named fields of a tool's input. A field may
/// hold one text or a list of texts.
fn expand_input(input: &Map<String, Value>, fields: Fields, state: &SessionState) -> Expanded {
    let markers = state.markers();
    let mut updated = input.clone();
    let mut count = 0usize;
    let mut problems: Vec<Problem> = Vec::new();
    for (name, kind) in fields {
        let mut expand = |text: &mut String| {
            let pieces = pieces(text, &markers, state);
            if pieces
                .iter()
                .any(|piece| matches!(piece, Piece::Alias { .. }))
            {
                *text = write_out(&pieces, *kind, &mut count, &mut problems);
            }
        };
        match updated.get_mut(*name) {
            Some(Value::String(text)) => expand(text),
            Some(Value::Array(items)) => {
                for item in items {
                    if let Value::String(text) = item {
                        expand(text);
                    }
                }
            }
            _ => {}
        }
    }
    if !problems.is_empty() {
        return Expanded::Refused {
            reason: refusal(&problems),
            aliases: problems.len(),
        };
    }
    if count == 0 {
        return Expanded::Nothing;
    }
    Expanded::Changed {
        input: updated,
        count,
    }
}

/// A stretch of text, or one alias of the session found in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Piece<'a> {
    Text(&'a str),
    Alias {
        marker: char,
        number: usize,
        value: &'a str,
        /// The alias had a `;` after its number, in front of a digit, another
        /// `;` or an `=`. In packed text that `;` only ends the number and is
        /// not part of the text.
        ended: bool,
    },
}

/// Splits `text` at the aliases of this session. Only a marker followed by a
/// number the session really handed out counts; any other use of a marker
/// character stays text.
fn pieces<'a>(text: &'a str, markers: &[char], state: &'a SessionState) -> Vec<Piece<'a>> {
    let mut out = Vec::new();
    let mut text_from = 0;
    let mut search_from = 0;
    while let Some(found) = text[search_from..].find(markers) {
        let start = search_from + found;
        let marker = text[start..]
            .chars()
            .next()
            .expect("found a character here");
        let digits_from = start + marker.len_utf8();
        let digits = text[digits_from..]
            .bytes()
            .take_while(u8::is_ascii_digit)
            .count();
        let known = text[digits_from..digits_from + digits]
            .parse::<usize>()
            .ok()
            .filter(|_| !text[digits_from..].starts_with('0'))
            .and_then(|number| Some((number, state.value(marker, number)?)));
        let Some((number, value)) = known else {
            search_from = digits_from;
            continue;
        };
        if text_from < start {
            out.push(Piece::Text(&text[text_from..start]));
        }
        let mut end = digits_from + digits;
        let ended = text[end..].strip_prefix(';').is_some_and(|after| {
            after.starts_with(|c: char| c.is_ascii_digit() || c == ';' || c == '=')
        });
        if ended {
            end += 1;
        }
        out.push(Piece::Alias {
            marker,
            number,
            value,
            ended,
        });
        text_from = end;
        search_from = end;
    }
    if text_from < text.len() {
        out.push(Piece::Text(&text[text_from..]));
    }
    out
}

/// Why an alias in a command was not written out.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Problem {
    marker: char,
    number: usize,
    value: String,
    kind: Field,
    /// True if the trouble is a `;` after the number that can be read in two
    /// ways; false if it is the characters of the alias's text.
    semicolon: bool,
}

/// Puts the pieces together again with every alias written out.
///
/// In a path, a pattern or a prompt the alias's text goes in as it is, and a
/// `;` that only ended the number is dropped, as in packed text.
///
/// A command is different, because a shell does not read every character as
/// plain text. The text of an alias comes from tool output: a folder named
/// `Application Support`, or a file name with `$(...)` in it that somebody
/// else chose. Pasted into a command, the first turns one argument into two
/// and the second runs a command the model never wrote. So in a command an
/// alias is written out only if its text is made of characters a shell reads
/// as themselves. Otherwise nothing is written out and the problem is noted,
/// and the caller stops the command and tells the model why. The same goes
/// for `§1;2`, which is the text of `§1` followed by `2` in packed text but
/// two commands in a shell.
fn write_out(
    pieces: &[Piece<'_>],
    kind: Field,
    count: &mut usize,
    problems: &mut Vec<Problem>,
) -> String {
    let mut out = String::new();
    for piece in pieces {
        match *piece {
            Piece::Text(text) => out.push_str(text),
            Piece::Alias {
                marker,
                number,
                value,
                ended,
            } => {
                let unsafe_text = !value.chars().all(|c| reads_as_itself(c, kind));
                let two_readings = ended && kind != Field::Plain;
                if unsafe_text || two_readings {
                    let seen = problems
                        .iter()
                        .any(|p| p.marker == marker && p.number == number);
                    if !seen {
                        problems.push(Problem {
                            marker,
                            number,
                            value: value.to_string(),
                            kind,
                            semicolon: !unsafe_text,
                        });
                    }
                } else {
                    out.push_str(value);
                    *count += 1;
                }
            }
        }
    }
    out
}

/// True if `c` means only itself wherever it stands in a command line of
/// this kind: unquoted, inside quotes or in a here-document.
fn reads_as_itself(c: char, kind: Field) -> bool {
    match kind {
        Field::Plain => true,
        // The characters `shlex.quote` in Python leaves unquoted.
        Field::Shell => c.is_alphanumeric() || "_@%+=:,./-".contains(c),
        Field::PowerShell => c.is_alphanumeric() || "_./\\:-".contains(c),
    }
}

/// The message the model gets when a command is stopped.
fn refusal(problems: &[Problem]) -> String {
    let mut text = String::from(
        "steno stopped this command before it ran. It holds a short form from earlier output \
         that steno cannot safely write out inside a command:",
    );
    for problem in problems.iter().take(LISTED_IN_REFUSAL) {
        let alias = format!("{}{}", problem.marker, problem.number);
        let mut value: String = problem.value.chars().take(QUOTED_IN_REFUSAL).collect();
        if value.len() < problem.value.len() {
            value.push_str(" (cut off here; the earlier output has all of it)");
        }
        if problem.semicolon {
            text.push_str(&format!(
                "\n{alias}; in front of a digit, another ; or = can be read in two ways. {alias} stands for: {value}"
            ));
        } else {
            text.push_str(&format!(
                "\n{alias} stands for text with a character that a shell does not read as plain text, \
                 such as a space, a quote or $. The text is: {value}"
            ));
        }
    }
    if problems.len() > LISTED_IN_REFUSAL {
        text.push_str(&format!(
            "\nand {} more.",
            problems.len() - LISTED_IN_REFUSAL
        ));
    }
    let first = &problems[0];
    let split = match first.kind {
        Field::PowerShell => format!("('{}' + '{}')", first.marker, first.number),
        _ => format!("{}''{}", first.marker, first.number),
    };
    text.push_str(&format!(
        "\nSend the command again with the full text in place of each short form, quoted as the shell needs it. \
         If you mean the characters {}{} themselves and not what they stand for, write them as {split}, outside any quotes.",
        first.marker, first.number
    ));
    text
}

/// Writes out every alias of this session that occurs in `text`, as in a
/// path or a pattern.
///
/// Only a marker followed by a number the session really handed out is
/// touched; any other use of the marker character stays as it is. A `;` after
/// the number is dropped only where the packer would have put one: in front
/// of a digit, another `;` or an `=`.
pub fn expand_text(text: &str, state: &SessionState, count: &mut usize) -> String {
    let pieces = pieces(text, &state.markers(), state);
    write_out(&pieces, Field::Plain, count, &mut Vec::new())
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
                count: 2
            }
        );
        let output = &answer.unwrap()["hookSpecificOutput"];
        assert!(output.get("permissionDecision").is_none());
        assert_eq!(
            output["updatedInput"]["command"],
            "cat /home/user/project/src/components/widgets/file_3.tsx; wc -l /var/lib/service/cache/objects/entry_7 # see §9 and § 1"
        );
        // Only the command is looked at. The note next to it is not.
        assert_eq!(output["updatedInput"]["description"], "look at §2");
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

    #[test]
    fn copilot_input_gets_its_aliases_written_out() {
        let mut state = SessionState::default();
        let (packed, _) = handle(&copilot_after("bash", &listing()), Some(&mut state));
        assert!(packed.unwrap()["modifiedResult"]["textResultForLlm"]
            .as_str()
            .unwrap()
            .contains("\n§1=/home/user/project/src/components/widgets\n"));
        let dir = "/home/user/project/src/components/widgets";
        let before = |tool: &str, args: Value| json!({"sessionId": "abc", "timestamp": 1, "cwd": "/", "toolCallId": "call_2", "toolName": tool, "toolArgs": args});

        let (answer, outcome) = handle(
            &before(
                "bash",
                json!({"command": "cat §1/file_3.tsx", "description": "look", "initial_wait": 30}),
            ),
            Some(&mut state),
        );
        assert_eq!(
            outcome,
            Outcome::Expanded {
                tool: "bash".into(),
                count: 1
            }
        );
        assert_eq!(
            answer.unwrap(),
            json!({"modifiedArgs": {"command": format!("cat {dir}/file_3.tsx"), "description": "look", "initial_wait": 30}})
        );

        // Arguments given as the JSON text the model wrote are read too.
        let (answer, _) = handle(
            &before("view", json!("{\"path\": \"§1/file_4.tsx\"}")),
            Some(&mut state),
        );
        assert_eq!(
            answer.unwrap(),
            json!({"modifiedArgs": {"path": format!("{dir}/file_4.tsx")}})
        );

        // Text that goes into a file stays as the model wrote it.
        let (answer, _) = handle(
            &before(
                "edit",
                json!({"path": "§1/file_5.tsx", "old_str": "§1", "new_str": "see §1"}),
            ),
            Some(&mut state),
        );
        assert_eq!(
            answer.unwrap(),
            json!({"modifiedArgs": {"path": format!("{dir}/file_5.tsx"), "old_str": "§1", "new_str": "see §1"}})
        );
        for (tool, args) in [
            (
                "create",
                json!({"path": "/tmp/terms.md", "file_text": "As set out in §1 above."}),
            ),
            ("apply_patch", json!({"patch": "+see §1"})),
            // Tools steno does not know, whatever they do with their text.
            (
                "filesystem-write_file",
                json!({"path": "§1/terms.md", "content": "As set out in §1 above."}),
            ),
            (
                "write_bash",
                json!({"shellId": "1", "input": "iAs set out in §1 above."}),
            ),
            ("sql", json!({"query": "select '§1'"})),
            ("bash", json!({"command": "ls -la", "description": "§1"})),
            ("bash", json!("not json §1")),
            ("bash", json!(["§1"])),
        ] {
            assert_eq!(
                handle(&before(tool, args), Some(&mut state)),
                (None, Outcome::Unchanged),
                "{tool}"
            );
        }

        // A search takes one place to look in or several.
        let (answer, _) = handle(
            &before(
                "grep",
                json!({"pattern": "widget", "paths": ["§1/file_6.tsx", "src", 7], "output_mode": "§1"}),
            ),
            Some(&mut state),
        );
        assert_eq!(
            answer.unwrap(),
            json!({"modifiedArgs": {"pattern": "widget", "paths": [format!("{dir}/file_6.tsx"), "src", 7], "output_mode": "§1"}})
        );
        let (answer, _) = handle(
            &before("glob", json!({"pattern": "*.tsx", "paths": "§1"})),
            Some(&mut state),
        );
        assert_eq!(
            answer.unwrap(),
            json!({"modifiedArgs": {"pattern": "*.tsx", "paths": dir}})
        );
        // Without a session there is nothing to write out.
        assert_eq!(
            handle(&before("bash", json!({"command": "cat §1/x"})), None),
            (None, Outcome::Unchanged)
        );
    }

    #[test]
    fn copilot_commands_are_stopped_in_copilots_shape() {
        let mut state = SessionState::default();
        let spaced: String = (0..40)
            .map(|i| format!("/Users/me/Library/Application Support/My App/cache/entry_{i}.bin\n"))
            .collect();
        assert!(handle(&copilot_after("bash", &spaced), Some(&mut state))
            .0
            .is_some());
        let before = |tool: &str, args: Value| json!({"sessionId": "abc", "timestamp": 1, "cwd": "/", "toolCallId": "call_2", "toolName": tool, "toolArgs": args});

        let (answer, outcome) = handle(
            &before("bash", json!({"command": "rm -rf §1/entry_3.bin"})),
            Some(&mut state),
        );
        assert_eq!(
            outcome,
            Outcome::Refused {
                tool: "bash".into(),
                aliases: 1
            }
        );
        let answer = answer.unwrap();
        assert_eq!(answer["permissionDecision"], "deny");
        assert!(answer.get("modifiedArgs").is_none());
        let reason = answer["permissionDecisionReason"].as_str().unwrap();
        assert!(
            reason.contains("/Users/me/Library/Application Support/My App/cache"),
            "{reason}"
        );

        // Reading the same file needs no shell.
        let (answer, _) = handle(
            &before("view", json!({"path": "§1/entry_3.bin"})),
            Some(&mut state),
        );
        assert_eq!(
            answer.unwrap(),
            json!({"modifiedArgs": {"path": "/Users/me/Library/Application Support/My App/cache/entry_3.bin"}})
        );
    }

    #[test]
    fn input_without_known_aliases_is_left_alone() {
        let mut state = SessionState::default();
        let event = json!({"hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_input": {"command": "echo §1"}});
        assert_eq!(handle(&event, Some(&mut state)).1, Outcome::Unchanged);
        handle(&bash_event(&listing()), Some(&mut state));
        let event = json!({"hook_event_name": "PreToolUse", "tool_name": "Task", "tool_input": {"prompt": "see §12 and ¶1", "n": 3}});
        assert_eq!(handle(&event, Some(&mut state)), (None, Outcome::Unchanged));
        assert_eq!(handle(&event, None), (None, Outcome::Unchanged));
    }

    #[test]
    fn text_that_goes_into_a_file_is_never_changed() {
        let mut state = SessionState::default();
        handle(&bash_event(&listing()), Some(&mut state));
        let dir = "/home/user/project/src/components/widgets";

        // A legal text, or steno's own documentation, has a `§1` of its own.
        // Tools steno does not know are left alone whole, whatever they do.
        let quiet = [
            (
                "Write",
                json!({"file_path": "/tmp/terms.md", "content": "As set out in §1 above."}),
            ),
            (
                "Edit",
                json!({"file_path": "/tmp/terms.md", "old_string": "see §1", "new_string": "see §1 and §2", "replace_all": false}),
            ),
            (
                "MultiEdit",
                json!({"file_path": "/tmp/terms.md", "edits": [{"old_string": "§1", "new_string": "§1."}]}),
            ),
            (
                "NotebookEdit",
                json!({"notebook_path": "/tmp/n.ipynb", "new_source": "print('§1')"}),
            ),
            (
                "mcp__filesystem__write_file",
                json!({"path": "§1/terms.md", "content": "As set out in §1 above."}),
            ),
            (
                "mcp__filesystem__edit_file",
                json!({"path": "/tmp/terms.md", "edits": [{"oldText": "see §1", "newText": "see §1 and §2"}]}),
            ),
            ("TodoWrite", json!({"todos": [{"content": "read §1"}]})),
            ("Read", json!({"file_path": 7, "note": "§1"})),
            ("Bash", json!("cat §1/file_3.tsx")),
        ];
        for (tool, input) in quiet {
            let event =
                json!({"hook_event_name": "PreToolUse", "tool_name": tool, "tool_input": input});
            assert_eq!(
                handle(&event, Some(&mut state)),
                (None, Outcome::Unchanged),
                "{tool}"
            );
        }

        // The file's own path is still written out, and nothing else is.
        let event = json!({
            "hook_event_name": "PreToolUse", "tool_name": "Edit",
            "tool_input": {"file_path": "§1/file_5.tsx", "old_string": "§1", "new_string": "§1;", "replace_all": true},
        });
        let (answer, outcome) = handle(&event, Some(&mut state));
        assert_eq!(
            outcome,
            Outcome::Expanded {
                tool: "Edit".into(),
                count: 1
            }
        );
        assert_eq!(
            answer.unwrap()["hookSpecificOutput"]["updatedInput"],
            json!({"file_path": format!("{dir}/file_5.tsx"), "old_string": "§1", "new_string": "§1;", "replace_all": true})
        );

        // A search: where to look and what for, and nothing else.
        let event = json!({
            "hook_event_name": "PreToolUse", "tool_name": "Grep",
            "tool_input": {"pattern": "§1/file_6", "path": "§1", "glob": "*.tsx", "output_mode": "§1"},
        });
        let (answer, _) = handle(&event, Some(&mut state));
        assert_eq!(
            answer.unwrap()["hookSpecificOutput"]["updatedInput"],
            json!({"pattern": format!("{dir}/file_6"), "path": dir, "glob": "*.tsx", "output_mode": "§1"})
        );
    }

    /// A session that knows `§1` as a folder with a space in its name and
    /// `§2` as one with shell code in it.
    fn session_with_awkward_names() -> SessionState {
        let mut state = SessionState::default();
        for folder in [
            "/Users/me/Library/Application Support/My App/cache/objects",
            "./build/$(id>pwned)/out;x/`whoami`/'q'/objects/deeply/nested",
        ] {
            let listing: String = (0..40)
                .map(|i| format!("{folder}/entry_{i}.bin\n"))
                .collect();
            let (answer, _) = handle(&bash_event(&listing), Some(&mut state));
            assert!(answer.is_some(), "{folder}");
        }
        assert_eq!(
            state.value('§', 1),
            Some("/Users/me/Library/Application Support/My App/cache/objects")
        );
        assert_eq!(
            state.value('§', 2),
            Some("./build/$(id>pwned)/out;x/`whoami`/'q'/objects/deeply/nested")
        );
        state
    }

    #[test]
    fn a_command_is_stopped_when_an_alias_would_change_what_it_does() {
        let mut state = session_with_awkward_names();
        for (command, named, not_named) in [
            ("rm -rf §1/entry_3.bin", "§1 stands for", "§2"),
            ("ls -la §2/entry_3.o", "§2 stands for", "§1 "),
            ("cat \"§1/entry_3.bin\" '§2/x'", "§2 stands for", "§3"),
        ] {
            let event = json!({
                "hook_event_name": "PreToolUse", "tool_name": "Bash",
                "tool_input": {"command": command, "description": "x"},
            });
            let (answer, outcome) = handle(&event, Some(&mut state));
            assert!(matches!(outcome, Outcome::Refused { .. }), "{command}");
            let output = &answer.unwrap()["hookSpecificOutput"];
            assert_eq!(output["hookEventName"], "PreToolUse");
            assert_eq!(output["permissionDecision"], "deny");
            // Nothing half done: no changed input goes with a refusal.
            assert!(output.get("updatedInput").is_none());
            let reason = output["permissionDecisionReason"].as_str().unwrap();
            assert!(reason.contains(named), "{reason}");
            assert!(!reason.contains(not_named), "{reason}");
            assert!(reason.contains("Send the command again"), "{reason}");
        }
        assert_eq!(state.expansions(), 0);

        // The model is given the text, so that it can send the command again.
        let event = json!({"hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_input": {"command": "ls §1"}});
        let (answer, outcome) = handle(&event, Some(&mut state));
        assert_eq!(
            outcome,
            Outcome::Refused {
                tool: "Bash".into(),
                aliases: 1
            }
        );
        let reason = answer.unwrap()["hookSpecificOutput"]["permissionDecisionReason"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(
            reason.contains("/Users/me/Library/Application Support/My App/cache/objects"),
            "{reason}"
        );
        assert!(reason.contains("write them as §''1"), "{reason}");

        // Written as the refusal says, the characters themselves go through.
        let event = json!({"hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_input": {"command": "grep -c §''1 terms.md"}});
        assert_eq!(handle(&event, Some(&mut state)), (None, Outcome::Unchanged));

        // In a path there is no shell, so the same alias is simply written out.
        let event = json!({"hook_event_name": "PreToolUse", "tool_name": "Read", "tool_input": {"file_path": "§1/entry_3.bin"}});
        let (answer, _) = handle(&event, Some(&mut state));
        assert_eq!(
            answer.unwrap()["hookSpecificOutput"]["updatedInput"]["file_path"],
            "/Users/me/Library/Application Support/My App/cache/objects/entry_3.bin"
        );
    }

    #[test]
    fn a_semicolon_that_can_be_read_two_ways_stops_a_command() {
        let mut state = SessionState::default();
        handle(&bash_event(&listing()), Some(&mut state));
        let value = "/home/user/project/src/components/widgets";
        let run = |state: &mut SessionState, command: &str| {
            let event = json!({"hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_input": {"command": command}});
            handle(&event, Some(state))
        };

        // A separator between two commands is plain to read.
        let (answer, _) = run(&mut state, "cd §1; ls && cd §1 ;2to3 -w .");
        assert_eq!(
            answer.unwrap()["hookSpecificOutput"]["updatedInput"]["command"],
            format!("cd {value}; ls && cd {value} ;2to3 -w .")
        );
        // These are not: `§1;2` is one word in packed text and two commands
        // in a shell, and `;;` ends a branch of a `case`.
        for command in [
            "cd §1;2to3 -w .",
            "case $x in a) ls §1;; b) echo b;; esac",
            "cd §1;=x",
        ] {
            let (answer, outcome) = run(&mut state, command);
            assert!(matches!(outcome, Outcome::Refused { .. }), "{command}");
            let reason = answer.unwrap()["hookSpecificOutput"]["permissionDecisionReason"]
                .as_str()
                .unwrap()
                .to_string();
            assert!(reason.contains("can be read in two ways"), "{reason}");
            assert!(reason.contains(value), "{reason}");
        }
    }

    #[test]
    fn powershell_has_its_own_plain_characters() {
        let mut state = SessionState::default();
        for folder in [
            "C:\\Users\\me\\project\\src\\components",
            "/srv/data/a,b@c/objects/deeply/nested",
        ] {
            let listing: String = (0..40)
                .map(|i| format!("{folder}/entry_{i}.bin\n"))
                .collect();
            assert!(
                handle(&bash_event(&listing), Some(&mut state)).0.is_some(),
                "{folder}"
            );
        }
        let run = |state: &mut SessionState, tool: &str, command: &str| {
            let event = json!({"hook_event_name": "PreToolUse", "tool_name": tool, "tool_input": {"command": command}});
            handle(&event, Some(state)).1
        };
        // A backslash is plain in PowerShell and an escape in a POSIX shell.
        assert!(matches!(
            run(&mut state, "PowerShell", "dir §1"),
            Outcome::Expanded { .. }
        ));
        assert!(matches!(
            run(&mut state, "Bash", "ls §1"),
            Outcome::Refused { .. }
        ));
        // `,` and `@` are plain in a POSIX shell and operators in PowerShell.
        assert!(matches!(
            run(&mut state, "Bash", "ls §2"),
            Outcome::Expanded { .. }
        ));
        assert!(matches!(
            run(&mut state, "PowerShell", "dir §2"),
            Outcome::Refused { .. }
        ));
    }

    #[test]
    fn in_a_path_a_semicolon_is_dropped_only_where_the_packer_put_one() {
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
        assert_eq!(expand_text("", &state, &mut count), "");
        assert_eq!(expand_text("§", &state, &mut count), "§");
    }
}
