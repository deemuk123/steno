//! Adding the hook to, and removing it from, Claude Code's settings file.
//!
//! The functions here only change a settings document held in memory. Reading
//! and writing the file is left to the caller, so that all of this can be
//! tested without touching anyone's real settings.

use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

/// The events the hook is registered for, with the tools each one matches.
/// Output is only replaced for the shell and for search; inputs of every tool
/// are checked for copied aliases.
pub const EVENTS: [(&str, &str); 2] = [("PostToolUse", "Bash|Grep"), ("PreToolUse", "*")];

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

/// The command line Claude Code should run: this program with `hook`.
pub fn hook_command(program: &Path) -> String {
    // Forward slashes work in every shell Claude Code uses, on Windows too,
    // and need no escaping inside double quotes.
    let path = program.to_string_lossy().replace('\\', "/");
    let plain = path
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-:".contains(c));
    if plain {
        format!("{path} hook")
    } else {
        format!("\"{path}\" hook")
    }
}

/// True if a hook command line was written by [`hook_command`], whatever the
/// path of the program.
pub fn is_ours(command: &str) -> bool {
    let Some(program) = command.trim().strip_suffix(" hook") else {
        return false;
    };
    let program = program.trim().trim_matches('"');
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let name = name.strip_suffix(".exe").unwrap_or(name);
    name == PROGRAM
}

/// The program path inside a command line written by [`hook_command`].
pub fn program_of(command: &str) -> Option<&str> {
    is_ours(command).then(|| {
        command
            .trim()
            .strip_suffix(" hook")
            .unwrap()
            .trim()
            .trim_matches('"')
    })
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
                "PreToolUse": [{"matcher": "*", "hooks": [{"type": "command", "command": COMMAND, "timeout": 10}]}],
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
        for ours in [
            "deemuk hook",
            "/a/b/deemuk hook",
            "\"C:/Program Files/steno/deemuk.exe\" hook",
            "  /x/deemuk  hook ",
        ] {
            assert!(is_ours(ours), "{ours}");
        }
        for other in [
            "deemuk",
            "deemuk pack",
            "rtk hook",
            "/a/deemuk-old hook",
            "notdeemuk hook",
            "deemuk hook --x",
        ] {
            assert!(!is_ours(other), "{other}");
        }
        assert_eq!(
            program_of("\"C:/Program Files/steno/deemuk.exe\" hook"),
            Some("C:/Program Files/steno/deemuk.exe")
        );
    }

    #[test]
    fn quotes_the_program_path_only_when_needed() {
        assert_eq!(
            hook_command(Path::new("/usr/local/bin/deemuk")),
            "/usr/local/bin/deemuk hook"
        );
        assert_eq!(
            hook_command(Path::new("/home/a user/bin/deemuk")),
            "\"/home/a user/bin/deemuk\" hook"
        );
        assert_eq!(
            hook_command(Path::new("C:\\Program Files\\steno\\deemuk.exe")),
            "\"C:/Program Files/steno/deemuk.exe\" hook"
        );
        assert!(is_ours(&hook_command(Path::new("C:\\tools\\deemuk.exe"))));
    }
}
