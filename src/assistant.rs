//! The commands that connect steno to Claude Code: `hook`, `init`,
//! `uninstall` and `doctor`.

use crate::{die, BIN};
use serde_json::Value;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use steno::hook::{self, install, state, Outcome};

/// `hook`: answer one event from stdin. Whatever goes wrong, the tool call
/// must go on as if steno were not there, so every failure ends in a silent,
/// successful exit.
pub fn hook() -> ! {
    std::panic::set_hook(Box::new(|_| {}));
    let answer = std::panic::catch_unwind(|| {
        if std::env::var_os(hook::OFF_VAR).is_some_and(|v| !v.is_empty()) {
            return None;
        }
        let mut input = String::new();
        std::io::stdin().read_to_string(&mut input).ok()?;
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

/// Handles an event with the session's state, if the event names a session.
/// When the session's state cannot be used, nothing is done at all: packing
/// without it could reuse an alias number the session already knows.
fn answer_event(event: &Value, sessions: &Path) -> (Option<Value>, Outcome) {
    match event.get("session_id").and_then(Value::as_str) {
        Some(id) => state::with_session(sessions, id, |state| hook::handle(event, Some(state)))
            .unwrap_or((None, Outcome::Unchanged)),
        None => hook::handle(event, None),
    }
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
/// leave half a settings file behind.
fn write_settings(path: &Path, text: &str) {
    let fail = |e: std::io::Error| -> ! { die(format!("cannot write {}: {e}", path.display())) };
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).unwrap_or_else(|e| fail(e));
    }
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
    let program = std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .unwrap_or_else(|e| die(format!("cannot find where {BIN} is installed: {e}")));
    let command = install::hook_command(&clean_windows_path(&program));
    install::add(&mut settings, &command)
        .unwrap_or_else(|e| die(format!("{e}. Nothing was changed.")));
    let text = render(&settings);

    if print {
        print!("{text}");
        return;
    }
    if original.as_deref() == Some(text.as_str()) {
        println!("Already set up in {}. Nothing to do.", path.display());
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
            println!(
                "Kept a copy of your settings as they were: {}",
                backup.display()
            );
        }
    }
    write_settings(&path, &text);
    println!("Added two hooks to {}:", path.display());
    println!("  after a shell command or a search, the output is packed when that saves tokens");
    println!("  before any tool runs, an alias copied into its input is written out in full");
    println!("They take effect in the next Claude Code session.");
    if project {
        println!("Claude Code only runs a project's hooks after you trust the project folder.");
    }
    println!();
    println!(
        "Check it:      {BIN} doctor{}",
        if project { " --project" } else { "" }
    );
    println!("Turn it off:   set {}=1 in the environment", hook::OFF_VAR);
    println!(
        "Remove it:     {BIN} uninstall{}",
        if project { " --project" } else { "" }
    );
}

/// On Windows `canonicalize` gives `\\?\C:\...`, which shells do not accept.
fn clean_windows_path(path: &Path) -> PathBuf {
    match path.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(plain) if !plain.starts_with("UNC") => PathBuf::from(plain),
        _ => path.to_path_buf(),
    }
}

pub fn uninstall(project: bool) {
    let path = settings_path(project);
    let (original, mut settings) = read_settings(&path);
    let removed = install::remove(&mut settings)
        .unwrap_or_else(|e| die(format!("{e}. Nothing was changed.")));
    if removed == 0 {
        println!("No steno hooks in {}.", path.display());
    } else {
        debug_assert!(original.is_some());
        write_settings(&path, &render(&settings));
        println!("Removed {removed} hook(s) from {}.", path.display());
    }
    if !project {
        let sessions = state::sessions_dir();
        if sessions.is_dir() {
            match std::fs::remove_dir_all(&sessions) {
                Ok(()) => println!("Deleted the session files in {}.", sessions.display()),
                Err(e) => println!("Could not delete {}: {e}", sessions.display()),
            }
        }
    }
    let backup = backup_path(&path);
    if backup.exists() {
        println!(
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
        println!("{} {text}", if good { "ok     " } else { "PROBLEM" });
        problems += usize::from(!good);
    };

    let me = std::env::current_exe().and_then(|p| p.canonicalize()).ok();
    println!(
        "{BIN} {} at {}",
        env!("CARGO_PKG_VERSION"),
        me.as_ref().map_or("?".into(), |p| p.display().to_string())
    );
    println!();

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
        Some((text, None)) => ok(
            false,
            format!("could not read a version number from `claude --version`: {text}"),
        ),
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
    println!();
    println!(
        "So far: {} session(s) with packed output, {} alias(es) handed out, {} written out again in tool inputs.",
        totals["sessions"], totals["aliases"], totals["expansions"]
    );
    println!("This checks the setup. It does not prove that Claude Code applied a replacement in a real session;");
    println!("for that, run a command with a long file listing in Claude Code and ask it to quote the first line it saw.");
    if problems > 0 {
        println!();
        die(format!("{problems} problem(s) found"));
    }
}

/// The text `claude --version` printed, and the version number in it.
fn claude_code_version() -> Option<(String, Option<Version>)> {
    let output = std::process::Command::new("claude")
        .arg("--version")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let version = text.split_whitespace().find_map(|word| {
        let mut parts = word.split('.').map(|part| part.parse::<u64>().ok());
        match (parts.next()??, parts.next()??, parts.next()??) {
            version if parts.next().is_none() => Some(version),
            _ => None,
        }
    });
    Some((text, version))
}
