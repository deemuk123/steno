//! The commands that connect steno to Claude Code: `hook`, `init`,
//! `uninstall` and `doctor`.

use crate::{die, BIN};
use serde_json::Value;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use steno::hook::{self, install, state, Outcome};

/// Prints a line for the person running the command. If nobody is reading
/// any more (`deemuk doctor | head -1`), the line is dropped and the work
/// goes on, so that an uninstall is never left half done.
macro_rules! say {
    () => {{
        let _ = writeln!(std::io::stdout());
    }};
    ($($arg:tt)*) => {{
        let _ = writeln!(std::io::stdout(), $($arg)*);
    }};
}

/// `hook`: answer one event from stdin. Whatever goes wrong, the tool call
/// must go on as if steno were not there, so every failure ends in a silent,
/// successful exit.
pub fn hook() -> ! {
    std::panic::set_hook(Box::new(|_| {}));
    let answer = std::panic::catch_unwind(|| {
        // The event is read even when the hook is switched off, so that the
        // assistant never finds the pipe closed while it is still writing.
        let mut input = String::new();
        std::io::stdin().read_to_string(&mut input).ok()?;
        if std::env::var_os(hook::OFF_VAR).is_some_and(|v| !v.is_empty()) {
            return None;
        }
        let event: Value = serde_json::from_str(&input).ok()?;
        answer_event(&event, &state::sessions_dir()).0
    });
    if let Ok(Some(answer)) = answer {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{answer}");
        let _ = out.flush();
    }
    std::process::exit(0);
}

/// Handles an event with the state of the session it names. When the event
/// names no session, or the session's state cannot be used, nothing is done
/// at all: packing without it would hand out alias numbers the session may
/// already know, and none of them could be written out again later.
fn answer_event(event: &Value, sessions: &Path) -> (Option<Value>, Outcome) {
    session_of(event)
        .and_then(|id| state::with_session(sessions, id, |state| hook::handle(event, Some(state))))
        .unwrap_or((None, Outcome::Unchanged))
}

fn session_of(event: &Value) -> Option<&str> {
    event.get("session_id").and_then(Value::as_str)
}

fn settings_path(project: bool) -> PathBuf {
    if project {
        let here = std::env::current_dir()
            .unwrap_or_else(|e| die(format!("cannot find the current folder: {e}")));
        install::project_settings_path(&here)
    } else {
        install::user_settings_path().unwrap_or_else(|| die("cannot find your home folder"))
    }
}

/// Reads a settings file. A missing or empty file is an empty document.
fn read_settings(path: &Path) -> (Option<String>, Value) {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return (None, Value::Object(Default::default()))
        }
        Err(e) => die(format!("cannot read {}: {e}", path.display())),
    };
    if text.trim().is_empty() {
        return (Some(text), Value::Object(Default::default()));
    }
    match serde_json::from_str(&text) {
        Ok(value) => (Some(text), value),
        Err(e) => die(format!(
            "{} is not valid JSON ({e}). Nothing was changed. Fix the file and run this again.",
            path.display()
        )),
    }
}

fn render(settings: &Value) -> String {
    let mut text = serde_json::to_string_pretty(settings).expect("a JSON value can be written");
    text.push('\n');
    text
}

/// Writes `text` to `path` through a temporary file, so that a crash cannot
/// leave half a settings file behind. If `path` is a link to a file kept
/// somewhere else (a dotfiles folder, say), that file is the one written, and
/// the link stays a link.
fn write_settings(path: &Path, text: &str) {
    let fail = |e: std::io::Error| -> ! { die(format!("cannot write {}: {e}", path.display())) };
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).unwrap_or_else(|e| fail(e));
    }
    let is_link = path
        .symlink_metadata()
        .is_ok_and(|found| found.file_type().is_symlink());
    let target = if is_link {
        std::fs::canonicalize(path).unwrap_or_else(|e| fail(e))
    } else {
        path.to_path_buf()
    };
    let path = target.as_path();
    let temporary = path.with_extension("json.steno-tmp");
    std::fs::write(&temporary, text).unwrap_or_else(|e| fail(e));
    std::fs::rename(&temporary, path).unwrap_or_else(|e| {
        let _ = std::fs::remove_file(&temporary);
        fail(e)
    });
}

fn backup_path(path: &Path) -> PathBuf {
    path.with_extension("json.before-steno")
}

pub fn init(project: bool, print: bool) {
    let path = settings_path(project);
    let (original, mut settings) = read_settings(&path);
    let command = install::hook_command(&this_program());
    install::add(&mut settings, &command)
        .unwrap_or_else(|e| die(format!("{e}. Nothing was changed.")));
    let text = render(&settings);

    if print {
        let _ = write!(std::io::stdout(), "{text}");
        return;
    }
    if original.as_deref() == Some(text.as_str()) {
        say!("Already set up in {}. Nothing to do.", path.display());
        return;
    }
    if let Some(original) = &original {
        let backup = backup_path(&path);
        if !backup.exists() {
            std::fs::write(&backup, original).unwrap_or_else(|e| {
                die(format!(
                    "cannot write the backup {}: {e}. Nothing was changed.",
                    backup.display()
                ))
            });
            say!(
                "Kept a copy of your settings as they were: {}",
                backup.display()
            );
        }
    }
    write_settings(&path, &text);
    say!("Added two hooks to {}:", path.display());
    say!("  after a shell command or a search, the output is packed when that saves tokens");
    say!("  before a tool runs, an alias the model copied into its command, path or search is written out in full");
    say!("They take effect in the next Claude Code session.");
    if project {
        say!("Claude Code only runs a project's hooks after you trust the project folder.");
    }
    say!();
    say!(
        "Check it:      {BIN} doctor{}",
        if project { " --project" } else { "" }
    );
    say!("Turn it off:   set {}=1 in the environment", hook::OFF_VAR);
    say!(
        "Remove it:     {BIN} uninstall{}",
        if project { " --project" } else { "" }
    );
}

/// Where this program is installed, as text for a hook line. Stops with an
/// explanation if no hook line can be written for that place.
fn this_program() -> String {
    let program = std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .unwrap_or_else(|e| die(format!("cannot find where {BIN} is installed: {e}")));
    install::program_text(&clean_windows_path(&program))
        .unwrap_or_else(|e| die(format!("{e}. Nothing was changed.")))
}

/// On Windows `canonicalize` gives `\\?\C:\...`, which shells do not accept.
fn clean_windows_path(path: &Path) -> PathBuf {
    match path.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(plain) => match plain.strip_prefix(r"UNC\") {
            Some(share) => PathBuf::from(format!(r"\\{share}")),
            None => PathBuf::from(plain),
        },
        None => path.to_path_buf(),
    }
}

/// Every place this command can see in which steno's hooks are still set up:
/// the user's settings and the settings of the folder it is run in. Hooks set
/// up in other projects cannot be seen from here.
fn still_set_up() -> Vec<PathBuf> {
    let mut places = Vec::new();
    if let Some(user) = install::user_settings_path() {
        places.push(user);
    }
    if let Ok(here) = std::env::current_dir() {
        let shared = install::project_settings_path(&here);
        places.push(shared.with_file_name("settings.local.json"));
        places.push(shared);
    }
    places.retain(|path| holds_our_hooks(path));
    places
}

/// True if the settings file at `path` has a steno hook in it. A file that
/// cannot be read as settings counts if it names the program at all, so that
/// a doubt never deletes anything.
fn holds_our_hooks(path: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(settings) => !install::installed(&settings).is_empty(),
        Err(_) => text.contains(BIN),
    }
}

/// Deletes the session files, unless hooks that use them are still set up
/// somewhere this command can see.
fn delete_sessions() {
    let sessions = state::sessions_dir();
    if !sessions.is_dir() {
        return;
    }
    let places = still_set_up();
    if let Some(first) = places.first() {
        say!(
            "Kept the session files in {}, because steno's hooks are still set up in {}{}.",
            sessions.display(),
            first.display(),
            if places.len() > 1 {
                " and elsewhere"
            } else {
                ""
            }
        );
        return;
    }
    match std::fs::remove_dir_all(&sessions) {
        Ok(()) => say!("Deleted the session files in {}.", sessions.display()),
        Err(e) => say!("Could not delete {}: {e}", sessions.display()),
    }
}

pub fn uninstall(project: bool) {
    let path = settings_path(project);
    let (original, mut settings) = read_settings(&path);
    let removed = install::remove(&mut settings)
        .unwrap_or_else(|e| die(format!("{e}. Nothing was changed.")));
    if removed == 0 {
        say!("No steno hooks in {}.", path.display());
    } else {
        debug_assert!(original.is_some());
        write_settings(&path, &render(&settings));
        say!("Removed {removed} hook(s) from {}.", path.display());
    }
    delete_sessions();
    let backup = backup_path(&path);
    if backup.exists() {
        say!(
            "The copy of your settings from before the first `{BIN} init` is still at {}.",
            backup.display()
        );
    }
}

/// Oldest Claude Code that lets a hook replace the output of built-in tools.
type Version = (u64, u64, u64);

const MIN_CLAUDE_CODE: Version = (2, 1, 121);

pub fn doctor(project: bool) {
    let mut problems = 0;
    let mut ok = |good: bool, text: String| {
        say!("{} {text}", if good { "ok     " } else { "PROBLEM" });
        problems += usize::from(!good);
    };

    let me = std::env::current_exe().and_then(|p| p.canonicalize()).ok();
    say!(
        "{BIN} {} at {}",
        env!("CARGO_PKG_VERSION"),
        me.as_ref().map_or("?".into(), |p| p.display().to_string())
    );
    say!();

    // 1. The settings file.
    let path = settings_path(project);
    let (_, settings) = read_settings(&path);
    let installed = install::installed(&settings);
    for (event, matcher) in install::EVENTS {
        match installed.iter().find(|(e, _, _)| e == event) {
            None => ok(
                false,
                format!(
                    "{event} hook is not in {}. Run: {BIN} init{}",
                    path.display(),
                    if project { " --project" } else { "" }
                ),
            ),
            Some((_, found_matcher, command)) => {
                let program = install::program_of(command).map(PathBuf::from);
                let exists = program.as_ref().is_some_and(|p| p.is_file());
                let same = program.as_ref().and_then(|p| p.canonicalize().ok()) == me;
                if !exists {
                    ok(false, format!("{event} hook points to a program that is not there: {command}. Run: {BIN} init"));
                } else if !same {
                    ok(
                        false,
                        format!(
                            "{event} hook runs another copy of {BIN}: {command}. Run: {BIN} init"
                        ),
                    );
                } else if found_matcher != matcher {
                    ok(false, format!("{event} hook matches \"{found_matcher}\" instead of \"{matcher}\". Run: {BIN} init"));
                } else {
                    ok(
                        true,
                        format!("{event} hook is set up in {}", path.display()),
                    );
                }
            }
        }
    }

    // 2. Claude Code itself.
    match claude_code_version() {
        None => ok(
            false,
            "could not run `claude --version`. Is Claude Code installed and on your PATH?".into(),
        ),
        // Not a problem with the setup: the hooks may work all the same.
        Some((text, None)) => {
            say!("note    could not read a version number from `claude --version`: {text}")
        }
        Some((_, Some(version))) => {
            let (a, b, c) = MIN_CLAUDE_CODE;
            ok(
                version >= MIN_CLAUDE_CODE,
                format!(
                    "Claude Code {}.{}.{} (replacing tool output needs {a}.{b}.{c} or newer)",
                    version.0, version.1, version.2
                ),
            );
        }
    }

    // 3. The hook itself, on a made-up event, with throwaway session state.
    let listing: String = (0..40)
        .map(|i| format!("/home/user/project/src/components/widgets/file_{i}.tsx\n"))
        .collect();
    let event = serde_json::json!({
        "session_id": "doctor", "hook_event_name": "PostToolUse", "tool_name": "Bash",
        "tool_response": {"stdout": listing, "stderr": "", "interrupted": false, "isImage": false},
    });
    let scratch = std::env::temp_dir().join(format!("steno-doctor-{}", std::process::id()));
    let started = std::time::Instant::now();
    let (answer, _) = answer_event(&event, &scratch);
    let took = started.elapsed();
    let packed = answer
        .as_ref()
        .and_then(|a| a["hookSpecificOutput"]["updatedToolOutput"]["stdout"].as_str());
    let restores = packed.is_some_and(|p| steno::pack::unpack(p).is_ok_and(|r| r == listing));
    ok(
        restores,
        format!(
            "a sample listing packs and restores exactly ({} ms)",
            took.as_millis()
        ),
    );
    let copied = serde_json::json!({
        "session_id": "doctor", "hook_event_name": "PreToolUse", "tool_name": "Bash",
        "tool_input": {"command": "cat §1/file_3.tsx"},
    });
    let (answer, _) = answer_event(&copied, &scratch);
    let expanded = answer.is_some_and(|a| {
        a["hookSpecificOutput"]["updatedInput"]["command"]
            == "cat /home/user/project/src/components/widgets/file_3.tsx"
    });
    ok(
        expanded,
        "an alias copied into a command is written out in full".into(),
    );
    let spaced: String = (0..40)
        .map(|i| format!("/home/user/My Project/src/components/widgets/file_{i}.tsx\n"))
        .collect();
    let mut event = event;
    event["tool_response"]["stdout"] = Value::String(spaced);
    answer_event(&event, &scratch);
    let mut copied = copied;
    copied["tool_input"]["command"] = Value::String("cat §2/file_3.tsx".into());
    let (answer, _) = answer_event(&copied, &scratch);
    let stopped = answer.is_some_and(|a| a["hookSpecificOutput"]["permissionDecision"] == "deny");
    ok(
        stopped,
        "a command is stopped, not changed, when the alias in it has a space".into(),
    );
    let _ = std::fs::remove_dir_all(&scratch);

    // 4. Where session state goes.
    let sessions = state::sessions_dir();
    let writable = std::fs::create_dir_all(&sessions).is_ok() && {
        let probe = sessions.join(".doctor-probe");
        let wrote = std::fs::write(&probe, "x").is_ok();
        let _ = std::fs::remove_file(&probe);
        wrote
    };
    ok(
        writable,
        format!("session files can be written to {}", sessions.display()),
    );

    if std::env::var_os(hook::OFF_VAR).is_some_and(|v| !v.is_empty()) {
        ok(
            false,
            format!("{} is set, so the hooks do nothing", hook::OFF_VAR),
        );
    }

    let totals = state::totals(&sessions);
    say!();
    say!(
        "So far: {} session(s) with packed output, {} alias(es) handed out, {} written out again in tool inputs.",
        totals["sessions"], totals["aliases"], totals["expansions"]
    );
    say!("This checks the setup. It does not prove that Claude Code applied a replacement in a real session;");
    say!("for that, run a command with a long file listing in Claude Code and ask it to quote the first line it saw.");
    if problems > 0 {
        say!();
        die(format!("{problems} problem(s) found"));
    }
}

/// The text `claude --version` printed, and the version number in it.
fn claude_code_version() -> Option<(String, Option<Version>)> {
    version_of(&["claude", "claude.cmd"])
}

/// Runs the first of `programs` that starts with `--version`. On Windows a
/// program installed through npm is a `.cmd` file, which is not found under
/// its bare name.
fn version_of(programs: &[&str]) -> Option<(String, Option<Version>)> {
    let output = programs.iter().find_map(|program| {
        std::process::Command::new(program)
            .arg("--version")
            .stdin(std::process::Stdio::null())
            .output()
            .ok()
    })?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let version = text.split_whitespace().find_map(version_in);
    Some((text, version))
}

/// Reads `1.2.3` from the start of a word, with or without a `v` in front
/// and whatever follows the third number (`1.2.3.`, `1.2.3-beta.1`).
fn version_in(word: &str) -> Option<Version> {
    let word = word.strip_prefix('v').unwrap_or(word);
    let mut numbers = word.splitn(3, '.').map(|part| {
        let digits = part.bytes().take_while(u8::is_ascii_digit).count();
        (digits > 0).then(|| part[..digits].parse::<u64>().ok())?
    });
    let first = word.split('.').next()?;
    if first.is_empty() || !first.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((numbers.next()??, numbers.next()??, numbers.next()??))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_numbers_are_read_with_whatever_comes_after_them() {
        for (text, version) in [
            ("2.1.358", Some((2, 1, 358))),
            ("1.0.129.", Some((1, 0, 129))),
            ("1.0.130-0.", Some((1, 0, 130))),
            ("1.0.130-beta.1", Some((1, 0, 130))),
            ("v1.0.129", Some((1, 0, 129))),
            ("1.2", None),
            ("Code)", None),
            ("x1.2.3", None),
            ("1.x.3", None),
        ] {
            assert_eq!(version_in(text), version, "{text}");
        }
    }

    #[test]
    fn an_event_without_a_session_gets_no_answer() {
        let listing: String = (0..40)
            .map(|i| format!("/home/user/project/src/components/widgets/file_{i}.tsx\n"))
            .collect();
        let scratch = std::env::temp_dir().join(format!("steno-no-session-{}", std::process::id()));
        for id in [
            Value::Null,
            serde_json::json!(12345),
            serde_json::json!("a.b"),
        ] {
            let event = serde_json::json!({
                "session_id": id, "hook_event_name": "PostToolUse", "tool_name": "Bash",
                "tool_response": {"stdout": listing, "stderr": ""},
            });
            assert_eq!(
                answer_event(&event, &scratch),
                (None, Outcome::Unchanged),
                "{id}"
            );
        }
        assert!(!scratch.exists() || std::fs::read_dir(&scratch).unwrap().next().is_none());
        let _ = std::fs::remove_dir_all(&scratch);
    }
}
