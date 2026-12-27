//! Adding the hook to, and removing it from, Claude Code's settings file.
//!
//! The functions here only change a settings document held in memory. Reading
//! and writing the file is left to the caller, so that all of this can be
//! tested without touching anyone's real settings.

use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

/// The events the hook is registered for, with the tools each one matches.
/// Output is only replaced for the shell and for search. Before a tool runs,
/// the hook is called for the tools whose input it knows how to read, and for
/// no others.
pub const EVENTS: [(&str, &str); 2] = [
    ("PostToolUse", "Bash|Grep"),
    (
        "PreToolUse",
        "Bash|PowerShell|Read|Grep|Glob|LS|Write|Edit|MultiEdit|NotebookEdit|Task|Agent",
    ),
];

/// The name the command is installed under.
const PROGRAM: &str = "deemuk";

/// Seconds Claude Code waits for the hook before it carries on without it.
const TIMEOUT_SECONDS: u64 = 10;

/// Claude Code's user settings file: `~/.claude/settings.json`, or the same
/// file under `CLAUDE_CONFIG_DIR` if that is set.
pub fn user_settings_path() -> Option<PathBuf> {
    let dir = match std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => dirs::home_dir()?.join(".claude"),
    };
    Some(dir.join("settings.json"))
}

/// A project's shared settings file.
pub fn project_settings_path(project: &Path) -> PathBuf {
    project.join(".claude").join("settings.json")
}

/// Why no hook line can be written for the place this program is installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnusablePath(pub String);

impl std::fmt::Display for UnusablePath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The path of the program as text for a hook line, or why it cannot be one.
/// A hook is found again by the name of its program, so a renamed copy is
/// refused too.
pub fn program_text(program: &Path) -> Result<String, UnusablePath> {
    let text = program.to_str().ok_or_else(|| {
        UnusablePath(format!(
            "{} is not valid UTF-8, so it cannot be written into a settings file. Install {PROGRAM} somewhere else",
            program.display()
        ))
    })?;
    if text.chars().any(char::is_control) {
        return Err(UnusablePath(format!(
            "{} has a control character in it. Install {PROGRAM} somewhere else",
            program.display()
        )));
    }
    let text = text_for_shells(text, cfg!(windows))?;
    if !named_like_us(&text) {
        return Err(UnusablePath(format!(
            "this copy of the program is named {text}. The hooks are found again by the name {PROGRAM}, so run a copy with that name"
        )));
    }
    Ok(text)
}

fn text_for_shells(path: &str, windows: bool) -> Result<String, UnusablePath> {
    if !windows {
        return Ok(path.to_string());
    }
    // Forward slashes work in every shell that runs hooks on Windows and
    // need no escaping. A few characters have no spelling that all of those
    // shells agree on.
    match path.chars().find(|c| "\"$`%".contains(*c)) {
        Some(odd) => Err(UnusablePath(format!(
            "{path} has a {odd} in it, which the shells that run hooks on Windows read in different ways. Install {PROGRAM} somewhere else"
        ))),
        None => Ok(path.replace('\\', "/")),
    }
}

fn named_like_us(program: &str) -> bool {
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    name.strip_suffix(".exe").unwrap_or(name) == PROGRAM
}

/// The command line Claude Code should run: this program with `hook`.
/// `program` is what [`program_text`] gave.
pub fn hook_command(program: &str) -> String {
    hook_command_for(program, cfg!(windows))
}

fn hook_command_for(program: &str, windows: bool) -> String {
    let plain = program
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-:".contains(c));
    if plain {
        format!("{program} hook")
    } else if windows {
        // `program_text` has made sure nothing in it needs more than this.
        format!("\"{program}\" hook")
    } else {
        format!("{} hook", single_quoted(program))
    }
}

/// `text` as one word for a POSIX shell, whatever it holds.
pub(crate) fn single_quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// Reads one word written by [`single_quoted`] from the start of `text`.
/// Returns the word and what follows it.
pub(crate) fn read_single_quoted(text: &str) -> Option<(String, &str)> {
    let mut word = String::new();
    let mut rest = text.strip_prefix('\'')?;
    loop {
        let end = rest.find('\'')?;
        word.push_str(&rest[..end]);
        rest = &rest[end + 1..];
        match rest.strip_prefix("\\''") {
            Some(more) => {
                word.push('\'');
                rest = more;
            }
            None => return Some((word, rest)),
        }
    }
}

/// The program path inside a command line written by [`hook_command`], by
/// this version or an earlier one, whatever the path of the program.
pub fn program_of(command: &str) -> Option<String> {
    let command = command.trim();
    let program = if command.starts_with('\'') {
        let (program, rest) = read_single_quoted(command)?;
        (rest.trim() == "hook").then_some(program)?
    } else {
        let program = command.strip_suffix(" hook")?.trim();
        let program = match program.strip_prefix('"') {
            Some(quoted) => quoted.strip_suffix('"')?,
            None => program,
        };
        if program.contains('"') || (!command.starts_with('"') && program.contains(' ')) {
            return None;
        }
        program.to_string()
    };
    named_like_us(&program).then_some(program)
}

/// True if a hook command line was written by [`hook_command`].
pub fn is_ours(command: &str) -> bool {
    program_of(command).is_some()
}

/// Every hook command of ours in `settings`, as (event, matcher, command).
pub fn installed(settings: &Value) -> Vec<(String, String, String)> {
    let mut found = Vec::new();
    let Some(events) = settings.get("hooks").and_then(Value::as_object) else {
        return found;
    };
    for (event, groups) in events {
        for group in groups.as_array().into_iter().flatten() {
            let matcher = group.get("matcher").and_then(Value::as_str).unwrap_or("");
            for hook in group
                .get("hooks")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(command) = hook
                    .get("command")
                    .and_then(Value::as_str)
                    .filter(|c| is_ours(c))
                {
                    found.push((event.clone(), matcher.to_string(), command.to_string()));
                }
            }
        }
    }
    found
}

/// Why a settings document cannot be changed safely.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnexpectedShape(pub &'static str);

impl std::fmt::Display for UnexpectedShape {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the settings file is not laid out as expected: {}",
            self.0
        )
    }
}

/// Removes every hook of ours from `settings`. Returns how many were removed.
/// Hooks of other tools, and everything else in the file, stay as they are.
pub fn remove(settings: &mut Value) -> Result<usize, UnexpectedShape> {
    // Work on a copy, so that a file that turns out to be odd halfway through
    // is not left half changed.
    let mut copy = settings.clone();
    let removed = remove_in_place(&mut copy)?;
    *settings = copy;
    Ok(removed)
}

fn remove_in_place(settings: &mut Value) -> Result<usize, UnexpectedShape> {
    let Some(root) = settings.as_object_mut() else {
        return Err(UnexpectedShape("the top level is not an object"));
    };
    let Some(hooks) = root.get_mut("hooks") else {
        return Ok(0);
    };
    let Some(events) = hooks.as_object_mut() else {
        return Err(UnexpectedShape("\"hooks\" is not an object"));
    };

    let mut removed = 0;
    for groups in events.values_mut() {
        let Some(groups) = groups.as_array_mut() else {
            return Err(UnexpectedShape("an event under \"hooks\" is not a list"));
        };
        let mut emptied = Vec::new();
        for (at, group) in groups.iter_mut().enumerate() {
            if let Some(list) = group.get_mut("hooks").and_then(Value::as_array_mut) {
                let before = list.len();
                list.retain(|hook| {
                    !hook
                        .get("command")
                        .and_then(Value::as_str)
                        .is_some_and(is_ours)
                });
                removed += before - list.len();
                if list.is_empty() && before > 0 {
                    emptied.push(at);
                }
            }
        }
        // A group that only held our hook goes with it.
        for at in emptied.into_iter().rev() {
            groups.remove(at);
        }
    }
    if removed > 0 {
        events.retain(|_, groups| groups.as_array().is_none_or(|g| !g.is_empty()));
        if events.is_empty() {
            root.remove("hooks");
        }
    }
    Ok(removed)
}

/// Makes `settings` call `command` for the events in [`EVENTS`]. Any earlier
/// hook of ours is replaced, so running this twice changes nothing more.
pub fn add(settings: &mut Value, command: &str) -> Result<(), UnexpectedShape> {
    let mut copy = settings.clone();
    remove_in_place(&mut copy)?;
    let root = copy.as_object_mut().expect("remove checked the top level");
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()));
    let events = hooks.as_object_mut().expect("remove checked \"hooks\"");
    for (event, matcher) in EVENTS {
        let groups = events
            .entry(event)
            .or_insert_with(|| Value::Array(Vec::new()));
        let groups = groups.as_array_mut().expect("remove checked every event");
        groups.push(json!({
            "matcher": matcher,
            "hooks": [{"type": "command", "command": command, "timeout": TIMEOUT_SECONDS}],
        }));
    }
    *settings = copy;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMMAND: &str = "/usr/local/bin/deemuk hook";

    #[test]
    fn adds_to_an_empty_file_and_removes_without_a_trace() {
        let mut settings = json!({});
        add(&mut settings, COMMAND).unwrap();
        assert_eq!(
            settings,
            json!({"hooks": {
                "PostToolUse": [{"matcher": "Bash|Grep", "hooks": [{"type": "command", "command": COMMAND, "timeout": 10}]}],
                "PreToolUse": [{"matcher": EVENTS[1].1, "hooks": [{"type": "command", "command": COMMAND, "timeout": 10}]}],
            }})
        );
        assert_eq!(installed(&settings).len(), 2);
        assert_eq!(remove(&mut settings).unwrap(), 2);
        assert_eq!(settings, json!({}));
    }

    #[test]
    fn leaves_everything_else_in_the_file_alone() {
        let original = json!({
            "model": "some-model",
            "permissions": {"allow": ["Bash(ls:*)"]},
            "hooks": {
                "PostToolUse": [
                    {"matcher": "Write|Edit", "hooks": [{"type": "command", "command": "prettier --write"}]},
                    {"matcher": "Bash", "hooks": [{"type": "command", "command": "other-tool hook"}, {"type": "command", "command": "/old/place/deemuk hook"}]},
                ],
                "Stop": [{"hooks": [{"type": "command", "command": "notify-send done"}]}],
            },
            "env": {"A": "1"},
        });
        let mut settings = original.clone();
        add(&mut settings, COMMAND).unwrap();
        add(&mut settings, COMMAND).unwrap();
        // The stale entry from another install path is gone, ours is there once.
        let ours = installed(&settings);
        assert_eq!(ours.len(), 2, "{ours:?}");
        assert!(ours.iter().all(|(_, _, command)| command == COMMAND));
        assert_eq!(
            settings["hooks"]["PostToolUse"][1]["hooks"],
            json!([{"type": "command", "command": "other-tool hook"}])
        );
        // Key order is kept, so the file does not get reshuffled.
        assert_eq!(
            settings.as_object().unwrap().keys().collect::<Vec<_>>(),
            ["model", "permissions", "hooks", "env"]
        );

        assert_eq!(remove(&mut settings).unwrap(), 2);
        let mut expected = original;
        expected["hooks"]["PostToolUse"][1]["hooks"]
            .as_array_mut()
            .unwrap()
            .pop();
        assert_eq!(settings, expected);
    }

    #[test]
    fn refuses_a_file_it_does_not_understand() {
        for mut odd in [
            json!([]),
            json!({"hooks": []}),
            json!({"hooks": {"PostToolUse": {}}}),
        ] {
            let before = odd.clone();
            assert!(add(&mut odd, COMMAND).is_err());
            assert_eq!(odd, before, "a refused file must not be changed");
        }
    }

    #[test]
    fn recognizes_its_own_command_lines_only() {
        for (ours, program) in [
            ("deemuk hook", "deemuk"),
            ("/a/b/deemuk hook", "/a/b/deemuk"),
            (
                "\"C:/Program Files/steno/deemuk.exe\" hook",
                "C:/Program Files/steno/deemuk.exe",
            ),
            ("  /x/deemuk  hook ", "/x/deemuk"),
            // What an earlier version wrote on Unix for a path with a space.
            (
                "\"/home/a user/bin/deemuk\" hook",
                "/home/a user/bin/deemuk",
            ),
            ("'/home/a user/bin/deemuk' hook", "/home/a user/bin/deemuk"),
            (
                "'/home/it'\\''s $HOME/deemuk' hook",
                "/home/it's $HOME/deemuk",
            ),
        ] {
            assert_eq!(program_of(ours).as_deref(), Some(program), "{ours}");
            assert!(is_ours(ours), "{ours}");
        }
        for other in [
            "deemuk",
            "deemuk pack",
            "rtk hook",
            "/a/deemuk-old hook",
            "notdeemuk hook",
            "deemuk hook --x",
            "/a b/deemuk hook",
            "'/a/deemuk' hook; rm -rf x",
            "'/a/deemuk'; /opt/other 'deemuk' hook",
            "\"/a/deemuk\" \"deemuk\" hook",
            "'/a/deemuk hook",
        ] {
            assert!(!is_ours(other), "{other}");
        }
    }

    #[test]
    fn quotes_the_program_path_so_that_a_shell_reads_it_as_one_word() {
        assert_eq!(
            hook_command_for("/usr/local/bin/deemuk", false),
            "/usr/local/bin/deemuk hook"
        );
        for odd in [
            "/home/a user/bin/deemuk",
            "/home/it's/deemuk",
            "/home/$HOME$(id)/`x`/deemuk",
            "/home/we\\ird/\"q\"/deemuk",
        ] {
            let command = hook_command_for(odd, false);
            assert!(
                command.starts_with('\'') && command.ends_with("' hook"),
                "{command}"
            );
            assert_eq!(program_of(&command).as_deref(), Some(odd), "{command}");
        }
        // On Windows the path is written with forward slashes and double
        // quotes, which every shell that runs hooks there understands.
        let windows = text_for_shells("C:\\Program Files\\steno\\deemuk.exe", true).unwrap();
        assert_eq!(windows, "C:/Program Files/steno/deemuk.exe");
        assert_eq!(
            hook_command_for(&windows, true),
            "\"C:/Program Files/steno/deemuk.exe\" hook"
        );
        assert_eq!(
            hook_command_for("C:/tools/deemuk.exe", true),
            "C:/tools/deemuk.exe hook"
        );
        for odd in [
            "C:\\a$b\\deemuk.exe",
            "C:\\50%\\deemuk.exe",
            "C:\\a`b\\deemuk.exe",
        ] {
            assert!(text_for_shells(odd, true).is_err(), "{odd}");
        }
        // Elsewhere a backslash is a character of the name like any other.
        assert_eq!(
            text_for_shells("/home/we\\ird/deemuk", false).unwrap(),
            "/home/we\\ird/deemuk"
        );
    }

    #[test]
    fn a_renamed_copy_or_an_unreadable_path_is_refused() {
        assert!(program_text(Path::new("/usr/local/bin/deemuk")).is_ok());
        let renamed = program_text(Path::new("/usr/local/bin/steno")).unwrap_err();
        assert!(
            renamed.0.contains("named /usr/local/bin/steno"),
            "{renamed}"
        );
        assert!(program_text(Path::new("/usr/lo\ncal/deemuk")).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let odd = std::ffi::OsStr::from_bytes(b"/home/\xff/deemuk");
            assert!(program_text(Path::new(odd)).is_err());
        }
    }

    #[test]
    fn the_matcher_lists_every_tool_whose_input_is_read() {
        let tools: Vec<&str> = crate::hook::expanded_tools().collect();
        assert_eq!(EVENTS[1], ("PreToolUse", tools.join("|").as_str()));
    }
}
