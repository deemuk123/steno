//! The commands that connect steno to a coding assistant: `hook`, `init`,
//! `uninstall` and `doctor`, for Claude Code and for GitHub Copilot CLI.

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
        let _ = writeln!(out, "{}", ascii_json(&answer));
        let _ = out.flush();
    }
    std::process::exit(0);
}

/// `value` as JSON with every character outside ASCII written as a `\u`
/// escape. The answer may pass through a shell or a console on its way to the
/// assistant (PowerShell on Windows re-encodes what a program prints), and
/// plain ASCII is the one thing none of them changes.
fn ascii_json(value: &Value) -> String {
    let text = value.to_string();
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            let mut units = [0u16; 2];
            for unit in c.encode_utf16(&mut units) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    out
}

/// Handles an event with the state of the session it names. When the event
/// names no session, or the session's state cannot be used, nothing is done
/// at all: packing without it would hand out alias numbers the session may
/// already know, and the model could not be told later what they stand for.
fn answer_event(event: &Value, sessions: &Path) -> (Option<Value>, Outcome) {
    session_of(event)
        .and_then(|id| state::with_session(sessions, id, |state| hook::handle(event, Some(state))))
        .unwrap_or((None, Outcome::Unchanged))
}

/// Claude Code calls it `session_id`, Copilot CLI `sessionId`.
fn session_of(event: &Value) -> Option<&str> {
    ["session_id", "sessionId"]
        .iter()
        .find_map(|name| event.get(name)?.as_str())
}

fn current_folder() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|e| die(format!("cannot find the current folder: {e}")))
}

fn settings_path(project: bool) -> PathBuf {
    if project {
        let here = current_folder();
        let path = install::project_settings_path(&here);
        stay_inside(&here, &path);
        path
    } else {
        install::user_settings_path().unwrap_or_else(|| die("cannot find your home folder"))
    }
}

/// Stops unless `path`, a file steno is about to read or write for a
/// project, really lies in the project folder `root`.
///
/// A repository can carry links, and a project's files come with the
/// repository. A settings file, or one of the folders above it, that is a
/// link would have steno read or write a file somewhere else: your own
/// settings, say. In your own configuration a link is yours and is followed;
/// in a project it is refused.
fn stay_inside(root: &Path, path: &Path) {
    if let Some(link) = link_on_the_way(root, path) {
        die(format!(
            "{} is a link. In a project {BIN} does not read or write through a link, because the link \
             may have come with the repository and may point at a file of your own. Nothing was changed.",
            link.display()
        ));
    }
}

/// The link, if `path` or a folder between it and `root` is one.
fn link_on_the_way(root: &Path, path: &Path) -> Option<PathBuf> {
    let is_link = |p: &Path| {
        p.symlink_metadata()
            .is_ok_and(|found| found.file_type().is_symlink())
    };
    if is_link(path) {
        return Some(path.to_path_buf());
    }
    let mut folder = path.parent();
    while let Some(current) = folder {
        if current == root {
            break;
        }
        if is_link(current) {
            return Some(current.to_path_buf());
        }
        folder = current.parent();
    }
    None
}

/// Stops if the file at `path` is marked read-only. Putting a new file in
/// its place would get around that mark.
fn may_be_written(path: &Path) {
    if std::fs::metadata(path).is_ok_and(|found| found.permissions().readonly()) {
        die(format!(
            "{} is read-only. Nothing was changed. Make it writable and run this again.",
            path.display()
        ));
    }
}

/// A byte-order mark, which some Windows editors put in front of a file.
const BOM: char = '\u{feff}';

/// Reads a settings file. A missing or empty file is an empty document.
fn read_settings(path: &Path) -> (Option<String>, Value) {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return (None, Value::Object(Default::default()))
        }
        Err(e) => die(format!("cannot read {}: {e}", path.display())),
    };
    let json = text.strip_prefix(BOM).unwrap_or(&text);
    if json.trim().is_empty() {
        return (Some(text), Value::Object(Default::default()));
    }
    match serde_json::from_str(json) {
        Ok(value) => (Some(text), value),
        Err(e) => die(format!(
            "{} is not valid JSON ({e}). Nothing was changed. Fix the file and run this again.",
            path.display()
        )),
    }
}

/// `settings` as the text of a settings file. `original` is the file as it
/// was: if it began with a byte-order mark, the new text does too.
fn render(settings: &Value, original: Option<&str>) -> String {
    let mut text = String::new();
    if original.is_some_and(|text| text.starts_with(BOM)) {
        text.push(BOM);
    }
    text.push_str(&serde_json::to_string_pretty(settings).expect("a JSON value can be written"));
    text.push('\n');
    text
}

/// Creates a file that must not be there yet and writes `text` to it, with
/// the permissions of `like` if that file exists. Whatever is at `path`
/// already, a link included, is left alone and is an error.
fn write_new(path: &Path, text: &str, like: &Path) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    // Nobody else reads the file while it is being written: it may hold the
    // tokens of a settings file that was private.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    let written = (|| {
        if let Ok(found) = std::fs::metadata(like) {
            file.set_permissions(found.permissions())?;
        }
        file.write_all(text.as_bytes())?;
        file.sync_all()
    })();
    if written.is_err() {
        drop(file);
        let _ = std::fs::remove_file(path);
    }
    written
}

/// Writes `text` to `path` through a new file beside it that then takes its
/// place, so that a crash cannot leave half a settings file behind. The file
/// keeps its permissions. If `path` is a link to a file kept somewhere else
/// (a dotfiles folder, say), that file is the one written, and the link stays
/// a link; for a project's file, [`stay_inside`] has refused a link already.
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
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let temporary = path.with_file_name(format!("{name}.steno-new-{}", std::process::id()));
    write_new(&temporary, text, path).unwrap_or_else(|e| fail(e));
    std::fs::rename(&temporary, path).unwrap_or_else(|e| {
        let _ = std::fs::remove_file(&temporary);
        fail(e)
    });
}

fn backup_path(path: &Path) -> PathBuf {
    path.with_extension("json.before-steno")
}

/// Keeps a copy of the settings as they were before the first `init`. A copy
/// that is there already is from that first time and is not written again.
fn keep_a_copy(path: &Path, original: &str) {
    let backup = backup_path(path);
    match backup.symlink_metadata() {
        Ok(found) if found.is_file() => return,
        Ok(_) => die(format!(
            "{} is in the place of the copy {BIN} keeps of your settings, and is not a file. \
             Nothing was changed. Move it away and run this again.",
            backup.display()
        )),
        Err(_) => {}
    }
    write_new(&backup, original, path).unwrap_or_else(|e| {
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

pub fn init(project: bool, print: bool) {
    let path = settings_path(project);
    let (original, mut settings) = read_settings(&path);
    let command = install::hook_command(&this_program());
    install::add(&mut settings, &command)
        .unwrap_or_else(|e| die(format!("{e}. Nothing was changed.")));
    let text = render(&settings, original.as_deref());

    if print {
        let _ = write!(std::io::stdout(), "{text}");
        return;
    }
    if original.as_deref() == Some(text.as_str()) {
        say!("Already set up in {}. Nothing to do.", path.display());
        return;
    }
    may_be_written(&path);
    if let Some(original) = &original {
        keep_a_copy(&path, original);
    }
    write_settings(&path, &text);
    say!("Added two hooks to {}:", path.display());
    say!("  after a shell command or a search, the output is packed when that saves tokens");
    say!("  before a tool runs, a call with an alias the model copied into it is stopped once, and the model is told what the alias stands for");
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
    let program = stable_name_of(&program).unwrap_or(program);
    install::program_text(&clean_windows_path(&program))
        .unwrap_or_else(|e| die(format!("{e}. Nothing was changed.")))
}

/// The name on `PATH` under which `program` is found, if it is found there
/// through a link. Package managers install each version in a folder of its
/// own and keep one link to the current one (Homebrew, Nix, GNU Stow). A hook
/// line that named the folder of this version would stop working with the
/// next upgrade; the link goes on working.
///
/// Only the first program of that name on `PATH` counts, the one a shell
/// would run. A link further down could be anyone's.
fn stable_name_of(program: &Path) -> Option<PathBuf> {
    let name = program.file_name()?;
    let first = std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(name))
        .find(|candidate| candidate.is_file())?;
    (first != program && first.canonicalize().is_ok_and(|real| real == program)).then_some(first)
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

/// Every place this command can see in which steno's hooks are still set up,
/// for either assistant: the user's own configuration and that of the folder
/// it is run in. Both assistants keep their sessions in the same folder.
/// Hooks set up in other projects cannot be seen from here.
fn still_set_up() -> Vec<PathBuf> {
    let mut places = Vec::new();
    let here = std::env::current_dir().ok();
    if let Some(user) = install::user_settings_path() {
        places.push(user);
    }
    places.retain(|path| holds_our_hooks(path));
    // A hook file someone changed by hand is not steno's to delete, but it
    // may well still run the hook.
    if let Some(user) = install::copilot::user_file() {
        if text_of(&user).is_some_and(|text| text.contains(BIN)) {
            places.push(user);
        }
    }

    // A project's files may have come with a repository. One that is a link,
    // or is no plain file, is not read: it counts as a place where the hooks
    // may still be set up.
    if let Some(here) = &here {
        let shared = install::project_settings_path(here);
        let top = install::copilot::project_root(here);
        for (root, path, settings) in [
            (here, shared.with_file_name("settings.local.json"), true),
            (here, shared, true),
            (&top, install::copilot::project_file(&top), false),
        ] {
            let Ok(found) = path.symlink_metadata() else {
                continue;
            };
            let in_doubt = link_on_the_way(root, &path).is_some() || !found.is_file();
            let held = in_doubt
                || if settings {
                    holds_our_hooks(&path)
                } else {
                    text_of(&path).is_some_and(|text| text.contains(BIN))
                };
            if held {
                places.push(path);
            }
        }
    }
    places
}

/// The text of a configuration file, if it is there and of a size such a
/// file can have.
fn text_of(path: &Path) -> Option<String> {
    const LARGEST: u64 = 16 * 1024 * 1024;
    let mut text = String::new();
    let read = std::fs::File::open(path)
        .ok()?
        .take(LARGEST + 1)
        .read_to_string(&mut text)
        .ok()?;
    (read as u64 <= LARGEST).then_some(text)
}

/// True if the settings file at `path` has a steno hook in it, or a hook
/// line someone built around the program. A file that cannot be read as
/// settings counts if it names the program at all. A doubt never deletes
/// anything.
fn holds_our_hooks(path: &Path) -> bool {
    let Some(text) = text_of(path) else {
        return false;
    };
    match serde_json::from_str::<Value>(text.strip_prefix(BOM).unwrap_or(&text)) {
        Ok(settings) => settings
            .get("hooks")
            .is_some_and(|hooks| hooks.to_string().contains(BIN)),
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
        may_be_written(&path);
        write_settings(&path, &render(&settings, original.as_deref()));
        say!("Removed {removed} hook(s) from {}.", path.display());
    }
    delete_sessions();
    let backup = backup_path(&path);
    if backup.is_file() {
        say!(
            "The copy of your settings from before the first `{BIN} init` is still at {}.",
            backup.display()
        );
    }
}

fn copilot_file(project: bool) -> PathBuf {
    if project {
        let root = install::copilot::project_root(&current_folder());
        let path = install::copilot::project_file(&root);
        stay_inside(&root, &path);
        path
    } else {
        install::copilot::user_file().unwrap_or_else(|| die("cannot find your home folder"))
    }
}

/// What is at the place of steno's Copilot hook file.
enum CopilotFile {
    Missing,
    /// Written by steno, for the program at this path, and not changed since.
    Ours {
        text: String,
        program: String,
    },
    /// Something else, or a steno file someone changed.
    NotOurs,
}

fn read_copilot_file(path: &Path) -> CopilotFile {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return CopilotFile::Missing,
        Err(e) => die(format!("cannot read {}: {e}", path.display())),
    };
    let program = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|file| install::copilot::program_in(&file));
    match program {
        Some(program) => CopilotFile::Ours { text, program },
        None => CopilotFile::NotOurs,
    }
}

pub fn init_copilot(project: bool, print: bool) {
    let path = copilot_file(project);
    let text = render(&install::copilot::hook_file(&this_program()), None);
    let flag = if project { " --project" } else { "" };
    if print {
        let _ = write!(std::io::stdout(), "{text}");
        return;
    }
    match read_copilot_file(&path) {
        CopilotFile::Ours { text: existing, .. } if existing == text => {
            say!("Already set up in {}. Nothing to do.", path.display());
            return;
        }
        CopilotFile::NotOurs => die(format!(
            "{} is there already and is not a file {BIN} wrote, or was changed since. Nothing was changed. \
             Move that file away, or add the hooks to it by hand: `{BIN} init --copilot{flag} --print` shows them.",
            path.display()
        )),
        CopilotFile::Ours { .. } | CopilotFile::Missing => {}
    }
    write_settings(&path, &text);
    say!("Wrote {} with two hooks:", path.display());
    say!("  after a shell command or a search, the output is packed when that saves tokens");
    say!("  before a tool runs, a call with an alias the model copied into it is stopped once, and the model is told what the alias stands for");
    say!("They take effect in the next GitHub Copilot CLI session. /env in a session lists the hooks it loaded.");
    if project {
        say!("Copilot CLI reads this folder's hooks when it is started anywhere in the repository, once you trust the folder.");
        say!("The file names this copy of {BIN} by its full path, so it only works as it is on this machine.");
    }
    say!();
    say!("Check it:      {BIN} doctor --copilot{flag}");
    say!("Turn it off:   set {}=1 in the environment", hook::OFF_VAR);
    say!("Remove it:     {BIN} uninstall --copilot{flag}");
}

pub fn uninstall_copilot(project: bool) {
    let path = copilot_file(project);
    match read_copilot_file(&path) {
        CopilotFile::Missing => say!("No steno hook file at {}.", path.display()),
        CopilotFile::NotOurs => say!(
            "{} is not a file {BIN} wrote, or was changed since, so it is left alone. Delete it yourself if you want it gone.",
            path.display()
        ),
        CopilotFile::Ours { .. } => {
            std::fs::remove_file(&path)
                .unwrap_or_else(|e| die(format!("cannot delete {}: {e}", path.display())));
            say!("Deleted {}.", path.display());
        }
    }
    delete_sessions();
}

/// A new folder in the temporary folder that only this user can use. It is
/// made by this call or not at all, so nothing that was put under its name
/// beforehand is ever used.
fn folder_of_our_own() -> Option<PathBuf> {
    let base = std::env::temp_dir();
    for attempt in 0..64u32 {
        let path = base.join(format!("steno-doctor-{}-{attempt}", std::process::id()));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        match builder.create(&path) {
            Ok(()) => return Some(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return None,
        }
    }
    None
}

/// Counts and prints the lines of a `doctor` run.
struct Report {
    problems: usize,
}

impl Report {
    fn ok(&mut self, good: bool, text: String) {
        say!("{} {text}", if good { "ok     " } else { "PROBLEM" });
        self.problems += usize::from(!good);
    }

    /// Something worth knowing that is not wrong with the setup.
    fn note(&mut self, text: String) {
        say!("note    {text}");
    }

    fn start() -> (Report, Option<PathBuf>) {
        let me = std::env::current_exe().and_then(|p| p.canonicalize()).ok();
        say!(
            "{BIN} {} at {}",
            env!("CARGO_PKG_VERSION"),
            me.as_ref().map_or("?".into(), |p| p.display().to_string())
        );
        say!();
        (Report { problems: 0 }, me)
    }

    /// Runs the hook on made-up events, with throwaway session state.
    fn try_the_hook(&mut self, copilot: bool) {
        let Some(scratch) = folder_of_our_own() else {
            self.note("could not make a temporary folder, so the hook was not tried".into());
            return;
        };
        let listing =
            |dir: &str| -> String { (0..40).map(|i| format!("{dir}/file_{i}.tsx\n")).collect() };
        let after = |text: &str| {
            if copilot {
                serde_json::json!({
                    "sessionId": "doctor", "toolName": "bash", "toolArgs": {"command": "find . -type f"},
                    "toolResult": {"resultType": "success", "textResultForLlm": text},
                })
            } else {
                serde_json::json!({
                    "session_id": "doctor", "hook_event_name": "PostToolUse", "tool_name": "Bash",
                    "tool_response": {"stdout": text, "stderr": "", "interrupted": false, "isImage": false},
                })
            }
        };
        let before = |command: &str| {
            if copilot {
                serde_json::json!({
                    "sessionId": "doctor", "toolName": "bash", "toolArgs": {"command": command},
                })
            } else {
                serde_json::json!({
                    "session_id": "doctor", "hook_event_name": "PreToolUse", "tool_name": "Bash",
                    "tool_input": {"command": command},
                })
            }
        };

        let dir = "/home/user/project/src/components/widgets";
        let started = std::time::Instant::now();
        let (answer, _) = answer_event(&after(&listing(dir)), &scratch);
        let took = started.elapsed();
        let packed = answer.as_ref().and_then(|a| {
            if copilot {
                a["modifiedResult"]["textResultForLlm"].as_str()
            } else {
                a["hookSpecificOutput"]["updatedToolOutput"]["stdout"].as_str()
            }
        });
        let restores =
            packed.is_some_and(|p| steno::pack::unpack(p).is_ok_and(|r| r == listing(dir)));
        self.ok(
            restores,
            format!(
                "a sample listing packs and restores exactly ({} ms)",
                took.as_millis()
            ),
        );

        let decision = |answer: &Option<Value>| -> Option<String> {
            let answer = answer.as_ref()?;
            let decision = if copilot {
                answer
            } else {
                &answer["hookSpecificOutput"]
            };
            (decision["permissionDecision"] == "deny")
                .then(|| decision["permissionDecisionReason"].as_str())?
                .map(str::to_string)
        };
        let call = before("cat §1/file_3.tsx");
        let (answer, _) = answer_event(&call, &scratch);
        let told = decision(&answer).is_some_and(|reason| reason.contains(dir));
        self.ok(
            told,
            "a call with an alias in it is stopped, and the model is told what the alias stands for"
                .into(),
        );
        let (again, _) = answer_event(&call, &scratch);
        self.ok(
            again.is_none(),
            "the same call sent again runs as it is: nothing is ever rewritten".into(),
        );
        let _ = std::fs::remove_dir_all(&scratch);
    }

    /// Where session state goes, the off switch, and the totals so far.
    fn finish(mut self, assistant: &str) {
        let sessions = state::sessions_dir();
        let writable = std::fs::create_dir_all(&sessions).is_ok() && {
            let probe = sessions.join(".doctor-probe");
            let wrote = std::fs::write(&probe, "x").is_ok();
            let _ = std::fs::remove_file(&probe);
            wrote
        };
        self.ok(
            writable,
            format!("session files can be written to {}", sessions.display()),
        );
        if std::env::var_os(hook::OFF_VAR).is_some_and(|v| !v.is_empty()) {
            self.ok(
                false,
                format!("{} is set, so the hooks do nothing", hook::OFF_VAR),
            );
        }

        let totals = state::totals(&sessions);
        say!();
        say!(
            "So far: {} session(s) with packed output, {} alias(es) handed out, {} tool call(s) stopped for an alias in them.",
            totals["sessions"], totals["aliases"], totals["stops"]
        );
        say!("This checks the setup. It does not prove that {assistant} applied a replacement in a real session;");
        say!("for that, run a command with a long file listing in {assistant} and ask it to quote the first line it saw.");
        if self.problems > 0 {
            say!();
            die(format!("{} problem(s) found", self.problems));
        }
    }
}

/// The Copilot CLI version the hooks were tried with.
const TRIED_COPILOT: Version = (1, 0, 129);

pub fn doctor_copilot(project: bool) {
    let (mut report, me) = Report::start();
    let flag = if project { " --project" } else { "" };

    // 1. The hook file.
    let path = copilot_file(project);
    let fix = format!("Run: {BIN} init --copilot{flag}");
    match read_copilot_file(&path) {
        CopilotFile::Missing => report.ok(false, format!("{} is not there. {fix}", path.display())),
        CopilotFile::NotOurs => report.ok(
            false,
            format!(
                "{} is not a file {BIN} wrote, or was changed since. Move it away, then: {BIN} init --copilot{flag}",
                path.display()
            ),
        ),
        CopilotFile::Ours { program, .. } => {
            let program = PathBuf::from(program);
            if !program.is_file() {
                report.ok(
                    false,
                    format!(
                        "{} points to a program that is not there: {}. {fix}",
                        path.display(),
                        program.display()
                    ),
                );
            } else if program.canonicalize().ok() != me {
                report.ok(
                    false,
                    format!(
                        "{} runs another copy of {BIN}: {}. {fix}",
                        path.display(),
                        program.display()
                    ),
                );
            } else {
                report.ok(true, format!("both hooks are set up in {}", path.display()));
            }
        }
    }

    // 2. Copilot CLI itself. The oldest version that lets a hook replace a
    //    tool's result is not documented, so an older one is a note, not a problem.
    match version_of(&["copilot", "copilot.cmd"]) {
        None => report.ok(
            false,
            "`copilot --version` did not start, failed, or did not answer in 5 seconds. Is GitHub Copilot CLI installed and on your PATH?"
                .into(),
        ),
        Some((text, None)) => report.note(format!(
            "could not read a version number from `copilot --version`: {text}"
        )),
        Some((_, Some(version))) => {
            let (a, b, c) = TRIED_COPILOT;
            report.ok(
                true,
                format!(
                    "GitHub Copilot CLI {}.{}.{} (the hooks were tried with {a}.{b}.{c}{})",
                    version.0,
                    version.1,
                    version.2,
                    if version < TRIED_COPILOT {
                        "; if output is not packed, update Copilot CLI"
                    } else {
                        ""
                    }
                ),
            );
        }
    }

    report.try_the_hook(true);
    report.finish("GitHub Copilot CLI");
}

/// Oldest Claude Code that lets a hook replace the output of built-in tools.
type Version = (u64, u64, u64);

const MIN_CLAUDE_CODE: Version = (2, 1, 121);

pub fn doctor(project: bool) {
    let (mut report, me) = Report::start();

    // 1. The settings file.
    let path = settings_path(project);
    let fix = format!("Run: {BIN} init{}", if project { " --project" } else { "" });
    let (_, settings) = read_settings(&path);
    let installed = install::installed(&settings);
    for (event, matcher) in install::EVENTS {
        match installed.iter().find(|(e, _, _)| e == event) {
            None => report.ok(
                false,
                format!("{event} hook is not in {}. {fix}", path.display()),
            ),
            Some((_, found_matcher, command)) => {
                let program = install::program_of(command).map(PathBuf::from);
                let exists = program.as_ref().is_some_and(|p| p.is_file());
                let same = program.as_ref().and_then(|p| p.canonicalize().ok()) == me;
                if !exists {
                    report.ok(
                        false,
                        format!(
                            "{event} hook points to a program that is not there: {command}. {fix}"
                        ),
                    );
                } else if !same {
                    report.ok(
                        false,
                        format!("{event} hook runs another copy of {BIN}: {command}. {fix}"),
                    );
                } else if found_matcher != matcher {
                    report.ok(false, format!("{event} hook matches \"{found_matcher}\" instead of \"{matcher}\". {fix}"));
                } else {
                    report.ok(
                        true,
                        format!("{event} hook is set up in {}", path.display()),
                    );
                }
            }
        }
    }

    // 2. Claude Code itself.
    match version_of(&["claude", "claude.cmd"]) {
        None => report.ok(
            false,
            "`claude --version` did not start, failed, or did not answer in 5 seconds. Is Claude Code installed and on your PATH?".into(),
        ),
        // Not a problem with the setup: the hooks may work all the same.
        Some((text, None)) => report.note(format!(
            "could not read a version number from `claude --version`: {text}"
        )),
        Some((_, Some(version))) => {
            let (a, b, c) = MIN_CLAUDE_CODE;
            report.ok(
                version >= MIN_CLAUDE_CODE,
                format!(
                    "Claude Code {}.{}.{} (replacing tool output needs {a}.{b}.{c} or newer)",
                    version.0, version.1, version.2
                ),
            );
        }
    }

    report.try_the_hook(false);
    report.finish("Claude Code");
}

/// How long `doctor` waits for an assistant to print its version. Some look
/// for an update first, which can hang without a network.
const VERSION_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// The text `<program> --version` printed, and the version number in it.
/// Runs the first of `programs` that starts with `--version`. On Windows a
/// program installed through npm is a `.cmd` file, which is not found under
/// its bare name. `None` if none starts, or the one that does fails or does
/// not finish in [`VERSION_WAIT`].
fn version_of(programs: &[&str]) -> Option<(String, Option<Version>)> {
    use std::process::{Command, Stdio};
    let mut child = programs.iter().find_map(|program| {
        Command::new(program)
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()
    })?;
    // The first line is read on the side, so that a program that leaves
    // something running with the pipe still open cannot hold this up.
    let mut output = child.stdout.take()?;
    let (send, line) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut printed = Vec::new();
        let mut piece = [0u8; 512];
        while printed.len() < 4096 && !printed.contains(&b'\n') {
            match output.read(&mut piece) {
                Ok(n) if n > 0 => printed.extend_from_slice(&piece[..n]),
                _ => break,
            }
        }
        let _ = send.send(printed);
    });
    let started = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < VERSION_WAIT => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    if !status.success() {
        return None;
    }
    let left = VERSION_WAIT.saturating_sub(started.elapsed());
    let printed = line
        .recv_timeout(left.max(std::time::Duration::from_millis(200)))
        .ok()?;
    let text = String::from_utf8_lossy(&printed).trim().to_string();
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
    fn answers_are_plain_ascii_and_still_the_same_json() {
        let value = serde_json::json!({"a": "§1 = caf\u{e9} \u{1F600} \"q\" \\ \n", "§": [1, "x"]});
        let text = ascii_json(&value);
        assert!(text.is_ascii(), "{text}");
        assert!(
            text.contains("\\u00a71") && text.contains("\\ud83d\\ude00"),
            "{text}"
        );
        assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), value);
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
        // Copilot's name for it is used when Claude Code's holds no text.
        let event = serde_json::json!({
            "session_id": null, "sessionId": 12345, "toolName": "bash",
            "toolResult": {"resultType": "success", "textResultForLlm": listing},
        });
        assert_eq!(answer_event(&event, &scratch), (None, Outcome::Unchanged));
        assert_eq!(
            session_of(&serde_json::json!({"session_id": null, "sessionId": "ok"})),
            Some("ok")
        );
        assert!(!scratch.exists() || std::fs::read_dir(&scratch).unwrap().next().is_none());
        let _ = std::fs::remove_dir_all(&scratch);
    }
}
