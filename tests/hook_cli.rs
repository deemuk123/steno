//! `deemuk hook`, `init` and `uninstall` as a coding assistant and its user
//! run them. Every test works in its own throwaway folders.

use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let root = std::env::temp_dir().join(format!("steno-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("assistant")).unwrap();
        Sandbox { root }
    }

    fn settings(&self) -> PathBuf {
        self.root.join("assistant").join("settings.json")
    }

    fn copilot_file(&self) -> PathBuf {
        self.root.join("copilot").join("hooks").join("steno.json")
    }

    /// The command with the sandbox's folders in place of the real ones. It
    /// runs inside the sandbox too, so that a `.claude` or `.github` folder
    /// of the checkout it was built from is never looked at.
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_deemuk"));
        command
            .args(args)
            .current_dir(&self.root)
            .env("STENO_CONFIG_DIR", self.root.join("steno"))
            .env("CLAUDE_CONFIG_DIR", self.root.join("assistant"))
            .env("COPILOT_HOME", self.root.join("copilot"))
            .env_remove("STENO_OFF")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn run(&self, args: &[&str], input: &str, extra: &[(&str, &str)]) -> Output {
        let mut command = self.command(args);
        for (key, value) in extra {
            command.env(key, value);
        }
        feed(start(&mut command), input)
    }

    /// Sends one event to the hook and returns what it printed, parsed.
    fn hook(&self, event: &Value) -> Option<Value> {
        let out = self.run(&["hook"], &event.to_string(), &[]);
        assert!(out.status.success(), "the hook never fails a tool call");
        assert!(out.stderr.is_empty(), "the hook is quiet");
        let text = String::from_utf8(out.stdout).unwrap();
        // Nothing a console or a shell on the way could garble.
        assert!(text.is_ascii(), "{text}");
        (!text.trim().is_empty())
            .then(|| serde_json::from_str(&text).expect("the hook prints JSON"))
    }
}

/// Held for reading while a program is started, and for writing while a
/// test writes a program file. Without it, a child that another test thread
/// has just forked can still hold a copy of the handle a program file is
/// being written through, and starting that program then fails with "Text
/// file busy".
static PROGRAMS: std::sync::RwLock<()> = std::sync::RwLock::new(());

/// Starts the program.
fn start(command: &mut Command) -> std::process::Child {
    let _no_program_is_being_written = PROGRAMS.read().unwrap_or_else(|e| e.into_inner());
    command.spawn().expect("the program starts")
}

/// Runs the program with nothing on its standard input.
fn finish(command: &mut Command) -> Output {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    start(command).wait_with_output().unwrap()
}

/// Puts a program file in place: a copy of the built program, or a script.
fn put_program(path: &Path, script: Option<&str>) {
    let _nothing_is_being_started = PROGRAMS.write().unwrap_or_else(|e| e.into_inner());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    match script {
        Some(text) => std::fs::write(path, text).unwrap(),
        None => {
            std::fs::copy(env!("CARGO_BIN_EXE_deemuk"), path).unwrap();
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// Writes `input` to the program and waits for it. A program that ends
/// without reading all of it is not a failure of the test.
fn feed(mut child: std::process::Child, input: &str) -> Output {
    match child.stdin.take().unwrap().write_all(input.as_bytes()) {
        Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => panic!("{e}"),
        _ => {}
    }
    child.wait_with_output().unwrap()
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn listing(folder: &str) -> String {
    (0..40)
        .map(|i| format!("/home/user/project/{folder}/components/widgets/file_{i}.tsx\n"))
        .collect()
}

fn after_bash(session: &str, stdout: &str) -> Value {
    json!({
        "session_id": session,
        "transcript_path": "/tmp/t.jsonl",
        "cwd": "/home/user/project",
        "hook_event_name": "PostToolUse",
        "tool_name": "Bash",
        "tool_input": {"command": "find . -type f", "description": "List files"},
        "tool_response": {
            "stdout": stdout,
            "stderr": "",
            "interrupted": false,
            "isImage": false,
            "noOutputExpected": false
        },
        "tool_use_id": "toolu_1"
    })
}

fn before(session: &str, tool: &str, input: Value) -> Value {
    json!({
        "session_id": session,
        "hook_event_name": "PreToolUse",
        "tool_name": tool,
        "tool_input": input,
        "tool_use_id": "toolu_2"
    })
}

#[test]
fn packs_a_listing_and_keeps_the_shape_of_the_result() {
    let sandbox = Sandbox::new("pack");
    let original = listing("src");
    let answer = sandbox
        .hook(&after_bash("s1", &original))
        .expect("a long listing is packed");

    let output = &answer["hookSpecificOutput"];
    assert_eq!(output["hookEventName"], "PostToolUse");
    let replaced = output["updatedToolOutput"].as_object().unwrap();
    // The same fields in the same order as the tool's own result; only the
    // text is different.
    let keys: Vec<&str> = replaced.keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "stdout",
            "stderr",
            "interrupted",
            "isImage",
            "noOutputExpected"
        ]
    );
    assert_eq!(replaced["stderr"], "");
    assert_eq!(replaced["interrupted"], false);
    let packed = replaced["stdout"].as_str().unwrap();
    assert!(packed.starts_with("[steno:3 §]"), "{packed}");
    assert!(packed.len() < original.len());
    assert_eq!(steno::pack::unpack(packed).unwrap(), original);
}

/// The reason of a stopped call, after checking the shape of the answer.
fn stopped(answer: &Option<Value>) -> String {
    let answer = answer.as_ref().expect("the call is stopped");
    let output = &answer["hookSpecificOutput"];
    assert_eq!(output["hookEventName"], "PreToolUse");
    assert_eq!(output["permissionDecision"], "deny");
    assert!(output.get("updatedInput").is_none(), "nothing is rewritten");
    output["permissionDecisionReason"]
        .as_str()
        .unwrap()
        .to_string()
}

#[test]
fn a_call_with_a_copied_alias_is_stopped_once_and_never_rewritten() {
    let sandbox = Sandbox::new("stop");
    sandbox.hook(&after_bash("s1", &listing("src"))).unwrap();
    let folder = "/home/user/project/src/components/widgets";

    let call = before(
        "s1",
        "Bash",
        json!({"command": "cat §1/file_3.tsx; wc -l §1/file_4.tsx", "timeout": 5000}),
    );
    let reason = stopped(&sandbox.hook(&call));
    assert!(
        reason.contains(&format!("§1 stands for: {folder}\n")),
        "{reason}"
    );
    assert!(reason.contains("changed nothing"), "{reason}");
    assert!(
        reason.contains("send the same call again unchanged"),
        "{reason}"
    );

    // The same call again is the model's answer that it means the characters
    // themselves. It runs as it is, this time and every time after.
    assert!(sandbox.hook(&call).is_none());
    assert!(sandbox.hook(&call).is_none());

    // Every tool whose input is read: a path, a pattern, a prompt.
    for (tool, input) in [
        ("Read", json!({"file_path": "§1/file_5.tsx"})),
        (
            "Edit",
            json!({"file_path": "§1/file_5.tsx", "old_string": "a", "new_string": "see §1"}),
        ),
        ("Glob", json!({"pattern": "§1/*.tsx"})),
        ("Grep", json!({"pattern": "widget", "path": "§1"})),
        (
            "Task",
            json!({"prompt": "Read every file in §1 and summarize."}),
        ),
        ("Monitor", json!({"command": "tail -f §1/app.log"})),
    ] {
        let reason = stopped(&sandbox.hook(&before("s1", tool, input)));
        assert!(reason.contains(folder), "{tool}: {reason}");
    }

    // What is not read: the note beside a command, text that goes into a
    // file, and every tool steno does not know.
    for (tool, input) in [
        ("Bash", json!({"command": "ls", "description": "List §1"})),
        (
            "Write",
            json!({"file_path": "/tmp/terms.md", "content": "As set out in §1 above."}),
        ),
        (
            "Edit",
            json!({"file_path": "/tmp/terms.md", "old_string": "§1", "new_string": "§ 1"}),
        ),
        (
            "mcp__filesystem__write_file",
            json!({"path": "§1/terms.md", "content": "As set out in §1 above."}),
        ),
        (
            "WebFetch",
            json!({"url": "https://example.com/§1", "prompt": "§1"}),
        ),
    ] {
        assert!(sandbox.hook(&before("s1", tool, input)).is_none(), "{tool}");
    }

    // Input without an alias, an alias the session never handed out, and
    // another session are all left alone.
    assert!(sandbox
        .hook(&before("s1", "Bash", json!({"command": "ls -la"})))
        .is_none());
    assert!(sandbox
        .hook(&before("s1", "Bash", json!({"command": "echo §7 and § 1"})))
        .is_none());
    assert!(sandbox
        .hook(&before(
            "s2",
            "Bash",
            json!({"command": "cat §1/file_3.tsx"})
        ))
        .is_none());
}

#[test]
fn text_that_would_do_harm_if_pasted_into_a_command_is_only_quoted_to_the_model() {
    let sandbox = Sandbox::new("harm");
    let spaced: String = (0..40)
        .map(|i| {
            format!("/Users/me/Library/Application Support/My App/cache/objects/entry_{i}.bin\n")
        })
        .collect();
    let code: String = (0..40)
        .map(|i| {
            format!("./build/$(id>pwned)/out;x/`whoami`/'q'/objects/deeply/nested/entry_{i}.o\n")
        })
        .collect();
    for (output, legend) in [
        (
            &spaced,
            "\n§1=/Users/me/Library/Application Support/My App/cache/objects\n",
        ),
        (
            &code,
            "\n§2=./build/$(id>pwned)/out;x/`whoami`/'q'/objects/deeply/nested\n",
        ),
    ] {
        let answer = sandbox.hook(&after_bash("s1", output)).unwrap();
        let packed = answer["hookSpecificOutput"]["updatedToolOutput"]["stdout"]
            .as_str()
            .unwrap();
        assert!(packed.contains(legend), "{packed}");
    }
    for (command, text) in [
        (
            "rm -rf §1/entry_3.bin",
            "§1 stands for: /Users/me/Library/Application Support/My App/cache/objects\n",
        ),
        (
            "ls -la §2/entry_3.o",
            "§2 stands for: ./build/$(id>pwned)/out;x/`whoami`/'q'/objects/deeply/nested\n",
        ),
    ] {
        let reason = stopped(&sandbox.hook(&before("s1", "Bash", json!({"command": command}))));
        assert!(reason.contains(text), "{reason}");
    }
}

#[test]
fn packed_text_from_another_place_does_not_decide_where_a_command_runs() {
    let sandbox = Sandbox::new("foreign");
    sandbox.hook(&after_bash("s1", &listing("src"))).unwrap();
    // A file that was packed by hand, printed by a tool: it has a §1 of its
    // own, and the model reads that legend.
    let foreign = steno::pack::pack(
        &(0..40)
            .map(|i| format!("/tmp/scratch/build/cache/objects/obj_{i}.o\n"))
            .collect::<String>(),
        &steno::pack::PackOptions::default(),
    )
    .text;
    assert!(
        foreign.contains("\n§1=/tmp/scratch/build/cache/objects\n"),
        "{foreign}"
    );
    assert!(sandbox.hook(&after_bash("s1", &foreign)).is_none());

    // Nothing is run on a guess about which §1 is meant.
    let reason = stopped(&sandbox.hook(&before(
        "s1",
        "Bash",
        json!({"command": "rm -rf §1/obj_3.o"}),
    )));
    assert!(
        reason.contains("§1 stands for: /home/user/project/src/components/widgets\n"),
        "{reason}"
    );
}

#[test]
fn an_event_that_names_no_session_is_left_alone() {
    let sandbox = Sandbox::new("nosession");
    for id in [json!(null), json!(12345), json!(""), json!(["s1"])] {
        let mut event = after_bash("s1", &listing("src"));
        event["session_id"] = id.clone();
        assert!(sandbox.hook(&event).is_none(), "{id}");
        event.as_object_mut().unwrap().remove("session_id");
        assert!(sandbox.hook(&event).is_none(), "no id at all");
    }
    let sessions = sandbox.root.join("steno").join("sessions");
    assert!(!sessions.exists() || std::fs::read_dir(&sessions).unwrap().next().is_none());
}

#[test]
fn alias_numbers_go_on_through_a_session() {
    let sandbox = Sandbox::new("numbers");
    let first = sandbox.hook(&after_bash("s1", &listing("src"))).unwrap();
    let second = sandbox.hook(&after_bash("s1", &listing("lib"))).unwrap();
    let text = |answer: &Value| {
        answer["hookSpecificOutput"]["updatedToolOutput"]["stdout"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert!(text(&first).contains("\n§1=/home/user/project/src/components/widgets\n"));
    assert!(text(&second).contains("\n§2=/home/user/project/lib/components/widgets\n"));
    assert_eq!(steno::pack::unpack(&text(&second)).unwrap(), listing("lib"));

    // Both stay known for the rest of the session.
    let reason =
        stopped(&sandbox.hook(&before("s1", "Bash", json!({"command": "diff §1/a §2/a"}))));
    assert!(reason.contains("§1 stands for: /home/user/project/src/components/widgets\n"));
    assert!(reason.contains("§2 stands for: /home/user/project/lib/components/widgets\n"));
}

#[test]
fn packs_search_results_too() {
    let sandbox = Sandbox::new("grep");
    let content: String = (1..=40)
        .map(|i| {
            format!(
                "/home/user/project/src/services/billing/invoice.rs:{i}:    fn step_{i}() {{}}\n"
            )
        })
        .collect();
    let event = json!({
        "session_id": "s1",
        "hook_event_name": "PostToolUse",
        "tool_name": "Grep",
        "tool_input": {"pattern": "fn ", "output_mode": "content"},
        "tool_response": {"mode": "content", "numFiles": 1, "filenames": [], "content": content, "numLines": 40}
    });
    let answer = sandbox.hook(&event).expect("search results are packed");
    let replaced = &answer["hookSpecificOutput"]["updatedToolOutput"];
    assert_eq!(replaced["mode"], "content");
    assert_eq!(replaced["numLines"], 40);
    let packed = replaced["content"].as_str().unwrap();
    assert_eq!(steno::pack::unpack(packed).unwrap(), content);
}

#[test]
fn does_nothing_when_there_is_nothing_to_gain_or_something_is_off() {
    let sandbox = Sandbox::new("quiet");
    // Short output, output that does not repeat, a file that was read, an
    // image, an event of another kind.
    assert!(sandbox.hook(&after_bash("s1", "ok\n")).is_none());
    let prose: String = (0..80)
        .map(|i| format!("word{i} is not word{} ", i + 1))
        .collect();
    assert!(sandbox.hook(&after_bash("s1", &prose)).is_none());
    let mut read = after_bash("s1", &listing("src"));
    read["tool_name"] = json!("Read");
    read["tool_response"] =
        json!({"type": "text", "file": {"filePath": "/x", "content": listing("src")}});
    assert!(sandbox.hook(&read).is_none());
    let mut image = after_bash("s1", &listing("src"));
    image["tool_response"]["isImage"] = json!(true);
    assert!(sandbox.hook(&image).is_none());
    let mut other = after_bash("s1", &listing("src"));
    other["hook_event_name"] = json!("Stop");
    assert!(sandbox.hook(&other).is_none());

    // Broken input never fails the tool call.
    for input in ["", "not json", "[1, 2", "{\"hook_event_name\": 7}", "null"] {
        let out = sandbox.run(&["hook"], input, &[]);
        assert!(out.status.success(), "{input:?}");
        assert!(out.stdout.is_empty(), "{input:?}");
    }

    // A session id that could leave the sessions folder is not used.
    let mut odd = after_bash("../../escape", &listing("src"));
    odd["tool_use_id"] = json!("x");
    assert!(sandbox.hook(&odd).is_none());
    assert!(!sandbox.root.join("escape.json").exists());

    // The off switch.
    let out = sandbox.run(
        &["hook"],
        &after_bash("s1", &listing("src")).to_string(),
        &[("STENO_OFF", "1")],
    );
    assert!(out.status.success());
    assert!(out.stdout.is_empty());
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn init_adds_two_hooks_and_uninstall_takes_only_those_out() {
    let sandbox = Sandbox::new("init");
    let theirs = json!({
        "model": "some-model",
        "hooks": {
            "PostToolUse": [
                {"matcher": "Write", "hooks": [{"type": "command", "command": "prettier --write"}]}
            ]
        },
        "permissions": {"allow": ["Bash(ls:*)"]}
    });
    let before = serde_json::to_string_pretty(&theirs).unwrap() + "\n";
    std::fs::write(sandbox.settings(), &before).unwrap();

    // --print shows the result and writes nothing.
    let printed = sandbox.run(&["init", "--print"], "", &[]);
    assert!(printed.status.success());
    assert!(String::from_utf8_lossy(&printed.stdout).contains(" hook\""));
    assert_eq!(std::fs::read_to_string(sandbox.settings()).unwrap(), before);

    let out = sandbox.run(&["init"], "", &[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let settings = read_json(&sandbox.settings());
    assert_eq!(settings["model"], "some-model");
    assert_eq!(settings["permissions"], theirs["permissions"]);
    let after = settings["hooks"]["PostToolUse"].as_array().unwrap();
    assert_eq!(after.len(), 2);
    assert_eq!(after[0], theirs["hooks"]["PostToolUse"][0]);
    assert_eq!(after[1]["matcher"], "Bash|Grep");
    assert!(after[1]["hooks"][0]["command"]
        .as_str()
        .unwrap()
        .ends_with(" hook"));
    let matcher = settings["hooks"]["PreToolUse"][0]["matcher"]
        .as_str()
        .unwrap();
    assert!(
        matcher.starts_with("Bash|") && matcher.contains("|Edit|"),
        "{matcher}"
    );
    // The settings from before are kept next to the file.
    let backup = sandbox.settings().with_extension("json.before-steno");
    assert_eq!(std::fs::read_to_string(&backup).unwrap(), before);

    // A second run changes nothing.
    let installed = std::fs::read_to_string(sandbox.settings()).unwrap();
    let again = sandbox.run(&["init"], "", &[]);
    assert!(String::from_utf8_lossy(&again.stdout).contains("Nothing to do"));
    assert_eq!(
        std::fs::read_to_string(sandbox.settings()).unwrap(),
        installed
    );

    // The hook that init wrote is one that runs.
    let command = after[1]["hooks"][0]["command"].as_str().unwrap();
    assert!(command.contains("deemuk"));

    // Session files exist after a packed result and are gone after uninstall.
    sandbox.hook(&after_bash("s1", &listing("src"))).unwrap();
    let sessions = sandbox.root.join("steno").join("sessions");
    assert!(sessions.join("s1.json").is_file());

    let out = sandbox.run(&["uninstall"], "", &[]);
    assert!(out.status.success());
    assert_eq!(read_json(&sandbox.settings()), theirs);
    assert!(!sessions.exists());
}

#[test]
fn init_starts_a_settings_file_when_there_is_none_and_refuses_a_broken_one() {
    let sandbox = Sandbox::new("fresh");
    let out = sandbox.run(&["init"], "", &[]);
    assert!(out.status.success());
    let settings = read_json(&sandbox.settings());
    assert_eq!(settings["hooks"].as_object().unwrap().len(), 2);
    let out = sandbox.run(&["uninstall"], "", &[]);
    assert!(out.status.success());
    assert!(read_json(&sandbox.settings()).get("hooks").is_none());

    std::fs::write(sandbox.settings(), "{ not json").unwrap();
    let out = sandbox.run(&["init"], "", &[]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("not valid JSON"));
    assert_eq!(
        std::fs::read_to_string(sandbox.settings()).unwrap(),
        "{ not json"
    );
}

#[test]
fn doctor_reports_on_the_setup() {
    let sandbox = Sandbox::new("doctor");
    let missing = sandbox.run(&["doctor"], "", &[]);
    assert!(!missing.status.success());
    let text = String::from_utf8_lossy(&missing.stdout).to_string();
    assert!(text.contains("PostToolUse hook is not in"), "{text}");

    sandbox.run(&["init"], "", &[]);
    let text = String::from_utf8_lossy(&sandbox.run(&["doctor"], "", &[]).stdout).to_string();
    assert!(text.contains("PostToolUse hook is set up"), "{text}");
    assert!(text.contains("PreToolUse hook is set up"), "{text}");
    assert!(
        text.contains("a sample listing packs and restores exactly"),
        "{text}"
    );
    assert!(
        text.contains("ok      a call with an alias in it is stopped, and the model is told"),
        "{text}"
    );
}

#[test]
fn uninstall_keeps_the_session_files_while_hooks_it_can_see_still_use_them() {
    let sandbox = Sandbox::new("shared");
    let project = sandbox.root.join(".claude").join("settings.json");
    let sessions = sandbox.root.join("steno").join("sessions");
    assert!(sandbox.run(&["init"], "", &[]).status.success());
    assert!(sandbox
        .run(&["init", "--project"], "", &[])
        .status
        .success());
    assert!(project.is_file());
    sandbox.hook(&after_bash("live", &listing("src"))).unwrap();
    assert!(sessions.join("live.json").is_file());

    // The user's hooks go, the project's stay, and so does the session.
    let out = sandbox.run(&["uninstall"], "", &[]);
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(text.contains("Kept the session files"), "{text}");
    assert!(sessions.join("live.json").is_file());
    let next = sandbox.hook(&after_bash("live", &listing("lib"))).unwrap();
    assert!(next["hookSpecificOutput"]["updatedToolOutput"]["stdout"]
        .as_str()
        .unwrap()
        .contains("\n§2=/home/user/project/lib/components/widgets\n"));

    // Running it again changes nothing. Taking the last hooks out does.
    assert!(sandbox.run(&["uninstall"], "", &[]).status.success());
    assert!(sessions.join("live.json").is_file());
    let out = sandbox.run(&["uninstall", "--project"], "", &[]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("Deleted the session files"));
    assert!(!sessions.exists());
}

#[test]
fn a_reader_that_stops_listening_does_not_stop_the_work() {
    let sandbox = Sandbox::new("closed");
    // Standard output is a pipe nobody reads from, as in `... | true`.
    let unheard = |args: &[&str]| {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let mut command = sandbox.command(args);
        command.stdout(writer);
        let out = feed(start(&mut command), "");
        let complaint = String::from_utf8_lossy(&out.stderr).to_string();
        assert!(!complaint.contains("panicked"), "{args:?}: {complaint}");
        assert_ne!(out.status.code(), Some(101), "{args:?}");
    };
    let sessions = sandbox.root.join("steno").join("sessions");
    std::fs::write(sandbox.settings(), "{\"model\": \"a\"}\n").unwrap();

    // Each command on the path where it has the most to say.
    unheard(&["init"]);
    assert_eq!(
        read_json(&sandbox.settings())["hooks"]
            .as_object()
            .unwrap()
            .len(),
        2
    );
    assert!(sandbox
        .settings()
        .with_extension("json.before-steno")
        .is_file());
    unheard(&["init"]);
    unheard(&["init", "--copilot"]);
    assert!(sandbox.copilot_file().is_file());
    unheard(&["init", "--copilot"]);
    sandbox.hook(&after_bash("s1", &listing("src"))).unwrap();
    unheard(&["doctor"]);
    unheard(&["doctor", "--copilot"]);
    unheard(&["uninstall", "--copilot"]);
    assert!(!sandbox.copilot_file().exists());
    assert!(sessions.join("s1.json").is_file());
    unheard(&["uninstall"]);
    assert_eq!(read_json(&sandbox.settings()), json!({"model": "a"}));
    assert!(!sessions.exists());

    // An error nobody reads still ends with the code of an error.
    std::fs::write(sandbox.settings(), "{ bad").unwrap();
    for args in [&["init"][..], &["uninstall"][..], &["doctor"][..]] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let mut command = sandbox.command(args);
        command.stderr(writer);
        let out = feed(start(&mut command), "");
        assert_eq!(out.status.code(), Some(1), "{args:?}");
    }
}

#[test]
fn the_copy_of_the_settings_is_from_before_the_first_init() {
    let sandbox = Sandbox::new("backup");
    let backup = sandbox.settings().with_extension("json.before-steno");
    let first = "{\"model\": \"first\"}\n";
    std::fs::write(sandbox.settings(), first).unwrap();
    assert!(sandbox.run(&["init"], "", &[]).status.success());
    assert_eq!(std::fs::read_to_string(&backup).unwrap(), first);

    assert!(sandbox.run(&["uninstall"], "", &[]).status.success());
    std::fs::write(sandbox.settings(), "{\"model\": \"second\"}\n").unwrap();
    assert!(sandbox.run(&["init"], "", &[]).status.success());
    assert_eq!(std::fs::read_to_string(&backup).unwrap(), first);
}

#[test]
fn what_init_does_not_need_to_understand_comes_through_as_it_was() {
    let sandbox = Sandbox::new("whole");
    // A byte-order mark, as some Windows editors write one, a number too
    // large for a machine word, and a number written with a trailing zero.
    let before =
        "\u{feff}{\n\t\"big\": 12345678901234567890123,\n\t\"rate\": 1.10,\n\t\"model\": \"a\"\n}";
    std::fs::write(sandbox.settings(), before).unwrap();
    let out = sandbox.run(&["init"], "", &[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    for step in ["init", "uninstall"] {
        let text = std::fs::read_to_string(sandbox.settings()).unwrap();
        assert!(text.starts_with('\u{feff}'), "{step}: {text}");
        assert!(
            text.contains("\"big\": 12345678901234567890123,"),
            "{step}: {text}"
        );
        assert!(text.contains("\"rate\": 1.10,"), "{step}: {text}");
        assert_eq!(text.contains("\"hooks\""), step == "init", "{step}: {text}");
        assert!(sandbox.run(&["uninstall"], "", &[]).status.success());
    }
}

#[cfg(unix)]
#[test]
fn a_private_settings_file_stays_private() {
    use std::os::unix::fs::PermissionsExt;
    let sandbox = Sandbox::new("private");
    let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
    std::fs::write(sandbox.settings(), "{\"env\": {\"TOKEN\": \"secret\"}}\n").unwrap();
    std::fs::set_permissions(sandbox.settings(), std::fs::Permissions::from_mode(0o600)).unwrap();

    assert!(sandbox.run(&["init"], "", &[]).status.success());
    assert_eq!(mode(&sandbox.settings()), 0o600);
    assert_eq!(
        mode(&sandbox.settings().with_extension("json.before-steno")),
        0o600
    );
    assert!(sandbox.run(&["uninstall"], "", &[]).status.success());
    assert_eq!(mode(&sandbox.settings()), 0o600);
}

/// A repository can carry links. `init --project` in a clone must not
/// follow one out of the project and write a file of the user's own.
#[cfg(unix)]
#[test]
fn links_that_come_with_a_project_are_not_read_or_written_through() {
    use std::os::unix::fs::symlink;
    let sandbox = Sandbox::new("planted");
    let run_in = |folder: &Path, args: &[&str]| {
        let mut command = sandbox.command(args);
        command.current_dir(folder);
        feed(start(&mut command), "")
    };
    let refused = |folder: &Path, args: &[&str]| {
        let out = run_in(folder, args);
        let complaint = String::from_utf8_lossy(&out.stderr).to_string();
        assert!(!out.status.success(), "{args:?} in {}", folder.display());
        assert!(complaint.contains("is a link"), "{args:?}: {complaint}");
    };
    let project = |name: &str| {
        let folder = sandbox.root.join(name);
        std::fs::create_dir_all(folder.join(".git")).unwrap();
        folder
    };
    let mine = "{\"model\": \"mine\", \"env\": {\"TOKEN\": \"secret\"}}\n";
    std::fs::write(sandbox.settings(), mine).unwrap();
    let notes = sandbox.root.join("notes.txt");
    std::fs::write(&notes, "my notes").unwrap();

    // The project's settings file is a link to the user's own settings.
    let one = project("one");
    std::fs::create_dir_all(one.join(".claude")).unwrap();
    symlink(
        sandbox.settings(),
        one.join(".claude").join("settings.json"),
    )
    .unwrap();
    for args in [
        &["init", "--project"][..],
        &["uninstall", "--project"][..],
        &["doctor", "--project"][..],
    ] {
        refused(&one, args);
    }
    assert!(!one
        .join(".claude")
        .join("settings.json.before-steno")
        .exists());

    // The folder above it is a link to the user's configuration folder.
    let two = project("two");
    symlink(sandbox.root.join("assistant"), two.join(".claude")).unwrap();
    refused(&two, &["init", "--project"]);

    // The same for Copilot's hook file and the folders above it.
    let three = project("three");
    std::fs::create_dir_all(three.join(".github").join("hooks")).unwrap();
    symlink(
        &notes,
        three.join(".github").join("hooks").join("steno.json"),
    )
    .unwrap();
    refused(&three, &["init", "--copilot", "--project"]);
    refused(&three, &["uninstall", "--copilot", "--project"]);
    let four = project("four");
    let elsewhere = sandbox.root.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    symlink(&elsewhere, four.join(".github")).unwrap();
    refused(&four, &["init", "--copilot", "--project"]);
    assert!(std::fs::read_dir(&elsewhere).unwrap().next().is_none());

    // A link where the copy of the settings would go, to a file that is not
    // there yet: nothing is created at the other end.
    let five = project("five");
    let settings = five.join(".claude").join("settings.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(&settings, "{\"a\": 1}\n").unwrap();
    let planted = sandbox
        .root
        .join("copilot")
        .join("hooks")
        .join("extra.json");
    std::fs::create_dir_all(planted.parent().unwrap()).unwrap();
    symlink(&planted, settings.with_extension("json.before-steno")).unwrap();
    let out = run_in(&five, &["init", "--project"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("Nothing was changed"));
    assert!(!planted.exists());
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), "{\"a\": 1}\n");

    // A link lying in wait under the name of a file steno might write on
    // its way is not written through either.
    let six = project("six");
    let settings = six.join(".claude").join("settings.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    for name in ["settings.json.steno-tmp", "settings.json.steno-new"] {
        symlink(sandbox.settings(), settings.with_file_name(name)).unwrap();
    }
    assert!(run_in(&six, &["init", "--project"]).status.success());
    assert!(settings.symlink_metadata().unwrap().is_file());

    // `uninstall` looks into the project's files to see whether hooks are
    // still set up there. A link among them is not followed, here to a pipe
    // that would never give an answer, and the session files are kept.
    let seven = project("seven");
    std::fs::create_dir_all(seven.join(".claude")).unwrap();
    let pipe = sandbox.root.join("pipe");
    let made = Command::new("mkfifo").arg(&pipe).status().unwrap();
    assert!(made.success());
    symlink(&pipe, seven.join(".claude").join("settings.local.json")).unwrap();
    sandbox.hook(&after_bash("s7", &listing("src"))).unwrap();
    for args in [&["uninstall"][..], &["uninstall", "--copilot"][..]] {
        let out = run_in(&seven, args);
        assert!(out.status.success(), "{args:?}");
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("Kept the session files"),
            "{args:?}"
        );
    }

    // After all of that, what belongs to the user is as it was.
    assert_eq!(std::fs::read_to_string(sandbox.settings()).unwrap(), mine);
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), "my notes");
}

#[cfg(unix)]
#[test]
fn doctor_does_not_wait_for_an_assistant_that_never_answers() {
    let sandbox = Sandbox::new("hang");
    assert!(sandbox.run(&["init"], "", &[]).status.success());
    let bin = sandbox.root.join("bin");
    put_program(&bin.join("claude"), Some("#!/bin/sh\nexec sleep 60\n"));
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let started = std::time::Instant::now();
    let out = sandbox.run(&["doctor"], "", &[("PATH", &path)]);
    assert!(started.elapsed() < std::time::Duration::from_secs(30));
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(text.contains("did not answer in 5 seconds"), "{text}");
    // The checks after it were still made.
    assert!(
        text.contains("a sample listing packs and restores exactly"),
        "{text}"
    );

    // Advice names the command that fixes what was found.
    let other = sandbox.root.join("other").join("deemuk");
    put_program(&other, None);
    let init = sandbox.command(&["init", "--project"]);
    let out = finish(
        Command::new(&other)
            .args(["init", "--project"])
            .current_dir(&sandbox.root)
            .envs(init.get_envs().filter_map(|(k, v)| Some((k, v?)))),
    );
    assert!(out.status.success());
    let out = sandbox.run(&["doctor", "--project"], "", &[]);
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(text.contains("runs another copy of deemuk"), "{text}");
    assert!(text.contains("Run: deemuk init --project"), "{text}");
}

/// `doctor` tries the hook in a temporary folder. A link put there under
/// the name it would use must not lead it into a folder of the user's.
#[cfg(unix)]
#[test]
fn doctor_makes_its_temporary_folder_itself() {
    let sandbox = Sandbox::new("planted-temp");
    assert!(sandbox.run(&["init"], "", &[]).status.success());
    let mine = sandbox.root.join("mine");
    let temp = sandbox.root.join("temp");
    std::fs::create_dir_all(&mine).unwrap();
    std::fs::create_dir_all(&temp).unwrap();
    let old = mine.join("package.json");
    std::fs::write(&old, "{}").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&old)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(90 * 86400))
        .unwrap();

    // The shell plants the links under its own process id and then becomes
    // the program, which keeps that id.
    let shell = sandbox.command(&[]);
    let program = shell.get_program().to_owned();
    let envs: Vec<_> = shell
        .get_envs()
        .filter_map(|(k, v)| Some((k.to_owned(), v?.to_owned())))
        .collect();
    let mut shell = Command::new("sh");
    shell
        .args([
            "-c",
            "ln -s \"$MINE\" \"$TMPDIR/steno-doctor-$$\"; ln -s \"$MINE\" \"$TMPDIR/steno-doctor-$$-0\"; exec \"$PROGRAM\" doctor",
        ])
        .current_dir(&sandbox.root)
        .envs(envs)
        .env("MINE", &mine)
        .env("TMPDIR", &temp)
        .env("PROGRAM", program);
    let out = finish(&mut shell);
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        text.contains("ok      a sample listing packs and restores exactly"),
        "{text}"
    );
    assert_eq!(
        std::fs::read_dir(&mine)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect::<Vec<_>>(),
        ["package.json"]
    );
}

#[cfg(unix)]
#[test]
fn a_settings_file_marked_read_only_is_not_replaced() {
    use std::os::unix::fs::PermissionsExt;
    let sandbox = Sandbox::new("read-only");
    let before = "{\"model\": \"a\"}\n";
    std::fs::write(sandbox.settings(), before).unwrap();
    std::fs::set_permissions(sandbox.settings(), std::fs::Permissions::from_mode(0o444)).unwrap();
    let out = sandbox.run(&["init"], "", &[]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("is read-only. Nothing was changed"));
    assert_eq!(std::fs::read_to_string(sandbox.settings()).unwrap(), before);
    assert!(!sandbox
        .settings()
        .with_extension("json.before-steno")
        .exists());
}

/// Package managers keep each version in a folder of its own and one link
/// to the current one. The hook line must name the link, or it stops
/// working with the next upgrade.
#[cfg(unix)]
#[test]
fn a_program_reached_through_a_link_on_the_path_is_named_by_that_link() {
    let sandbox = Sandbox::new("stable");
    let real = sandbox
        .root
        .join("Cellar")
        .join("2.0.0")
        .join("bin")
        .join("deemuk");
    put_program(&real, None);
    let prefix = sandbox.root.join("prefix").join("bin");
    std::fs::create_dir_all(&prefix).unwrap();
    let link = prefix.join("deemuk");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let path = format!(
        "{}:{}",
        prefix.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let through_the_link = |args: &[&str]| {
        let envs = sandbox.command(&[]);
        finish(
            Command::new(&link)
                .args(args)
                .current_dir(&sandbox.root)
                .envs(envs.get_envs().filter_map(|(k, v)| Some((k, v?))))
                .env("PATH", &path),
        )
    };
    // A link further down the PATH than the program itself is not the name
    // a shell would find, and may be anyone's.
    let behind = sandbox.root.join("behind");
    std::fs::create_dir_all(&behind).unwrap();
    std::os::unix::fs::symlink(&real, behind.join("deemuk")).unwrap();
    let envs = sandbox.command(&[]);
    let out = finish(
        Command::new(&real)
            .args(["init", "--print"])
            .current_dir(&sandbox.root)
            .envs(envs.get_envs().filter_map(|(k, v)| Some((k, v?))))
            .env(
                "PATH",
                format!(
                    "{}:{}:{}",
                    real.parent().unwrap().display(),
                    std::env::var("PATH").unwrap_or_default(),
                    behind.display()
                ),
            ),
    );
    let printed = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(printed.contains("Cellar/2.0.0/bin/deemuk"), "{printed}");
    assert!(!printed.contains("behind"), "{printed}");

    assert!(through_the_link(&["init"]).status.success());
    let line = read_json(&sandbox.settings())["hooks"]["PostToolUse"][0]["hooks"][0]["command"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(line.contains("prefix/bin/deemuk"), "{line}");
    assert!(!line.contains("Cellar"), "{line}");
    let out = through_the_link(&["doctor"]);
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        text.contains("ok      PostToolUse hook is set up"),
        "{text}"
    );
}

#[cfg(unix)]
#[test]
fn a_settings_file_that_is_a_link_stays_a_link() {
    let sandbox = Sandbox::new("link");
    let kept = sandbox.root.join("dotfiles");
    std::fs::create_dir_all(&kept).unwrap();
    std::fs::write(kept.join("settings.json"), "{\"model\": \"a\"}\n").unwrap();
    std::os::unix::fs::symlink(kept.join("settings.json"), sandbox.settings()).unwrap();

    assert!(sandbox.run(&["init"], "", &[]).status.success());
    assert!(sandbox
        .settings()
        .symlink_metadata()
        .unwrap()
        .file_type()
        .is_symlink());
    let written = read_json(&kept.join("settings.json"));
    assert_eq!(written["model"], "a");
    assert_eq!(written["hooks"].as_object().unwrap().len(), 2);

    assert!(sandbox.run(&["uninstall"], "", &[]).status.success());
    assert!(sandbox
        .settings()
        .symlink_metadata()
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(
        read_json(&kept.join("settings.json")),
        json!({"model": "a"})
    );
}

#[cfg(unix)]
#[test]
fn the_hook_line_init_writes_runs_wherever_the_program_is_installed() {
    let sandbox = Sandbox::new("places");
    for folder in [
        "plain",
        "a user's $HOME $(touch pwned)",
        "we\\ird `touch pwned` \"q\"",
    ] {
        let program = sandbox.root.join(folder).join("deemuk");
        put_program(&program, None);

        let init = sandbox.command(&["init"]);
        let init = finish(
            Command::new(&program)
                .args(["init"])
                .current_dir(&sandbox.root)
                .envs(init.get_envs().filter_map(|(k, v)| Some((k, v?)))),
        );
        assert!(
            init.status.success(),
            "{folder}: {}",
            String::from_utf8_lossy(&init.stderr)
        );
        let settings = read_json(&sandbox.settings());
        let line = settings["hooks"]["PostToolUse"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .to_string();

        // Run the line the way an assistant does: through a shell.
        let mut shell = Command::new("sh");
        shell
            .args(["-c", &line])
            .current_dir(&sandbox.root)
            .env("STENO_CONFIG_DIR", sandbox.root.join("steno"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let out = feed(
            start(&mut shell),
            &after_bash("s1", &listing("src")).to_string(),
        );
        assert!(
            out.status.success(),
            "{line}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("updatedToolOutput"),
            "{line}"
        );
        assert!(!sandbox.root.join("pwned").exists());
    }

    // A copy under another name could not be found again, so it is refused.
    let renamed = sandbox.root.join("plain").join("steno");
    put_program(&renamed, None);
    let before = std::fs::read_to_string(sandbox.settings()).unwrap();
    let out = finish(
        Command::new(&renamed)
            .args(["init"])
            .current_dir(&sandbox.root)
            .env("CLAUDE_CONFIG_DIR", sandbox.root.join("assistant"))
            .env("STENO_CONFIG_DIR", sandbox.root.join("steno")),
    );
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("Nothing was changed"));
    assert_eq!(std::fs::read_to_string(sandbox.settings()).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn doctor_ends_well_on_a_good_setup_whatever_the_version_line_looks_like() {
    let sandbox = Sandbox::new("versions");
    assert!(sandbox.run(&["init"], "", &[]).status.success());
    let bin = sandbox.root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    for (line, good, shown) in [
        ("2.1.358 (Claude Code)", true, "ok      Claude Code 2.1.358"),
        (
            "2.2.0-beta.1 (Claude Code)",
            true,
            "ok      Claude Code 2.2.0",
        ),
        (
            "Claude Code, some later way of saying it",
            true,
            "note    could not read a version number",
        ),
        (
            "2.1.100 (Claude Code)",
            false,
            "PROBLEM Claude Code 2.1.100",
        ),
    ] {
        put_program(
            &bin.join("claude"),
            Some(&format!("#!/bin/sh\necho '{line}'\n")),
        );
        let out = sandbox.run(&["doctor"], "", &[("PATH", &path)]);
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        assert!(text.contains(shown), "{line}: {text}");
        assert_eq!(out.status.success(), good, "{line}: {text}");
        assert!(
            text.contains("ok      the same call sent again runs as it is"),
            "{text}"
        );
    }
}

fn copilot_after(session: &str, tool: &str, text: &str) -> Value {
    json!({
        "sessionId": session,
        "timestamp": 1798342472541u64,
        "cwd": "/home/user/project",
        "toolCallId": "call_1",
        "toolName": tool,
        "toolArgs": {"command": "find . -type f", "description": "List files"},
        "toolResult": {"resultType": "success", "textResultForLlm": text}
    })
}

fn copilot_before(session: &str, tool: &str, args: Value) -> Value {
    json!({
        "sessionId": session,
        "timestamp": 1798342472565u64,
        "cwd": "/home/user/project",
        "toolCallId": "call_2",
        "toolName": tool,
        "toolArgs": args
    })
}

#[test]
fn copilot_events_are_answered_in_copilots_shape() {
    let sandbox = Sandbox::new("copilot-hook");
    // Copilot ends shell output with a line about the shell.
    let shown = format!("{}<shellId: 1 completed with exit code 0>", listing("src"));
    let answer = sandbox
        .hook(&copilot_after("c1", "bash", &shown))
        .expect("a long listing is packed");
    assert_eq!(
        answer.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["modifiedResult"]
    );
    assert_eq!(answer["modifiedResult"]["resultType"], "success");
    let packed = answer["modifiedResult"]["textResultForLlm"]
        .as_str()
        .unwrap();
    assert!(packed.starts_with("[steno:3 §"));
    assert!(packed.contains("\n§1=/home/user/project/src/components/widgets\n"));
    assert_eq!(steno::pack::unpack(packed).unwrap(), shown);

    // The numbers go on, and a file list from `glob` is packed as well.
    let second = sandbox
        .hook(&copilot_after("c1", "glob", &listing("lib")))
        .unwrap();
    assert!(second["modifiedResult"]["textResultForLlm"]
        .as_str()
        .unwrap()
        .contains("\n§2=/home/user/project/lib/components/widgets\n"));

    // A call with a copied alias is stopped once, with the reason in the
    // words Copilot hands to the model, and is never rewritten.
    let call = copilot_before(
        "c1",
        "bash",
        json!({"command": "diff §1/a §2/a", "description": "Compare §1", "initial_wait": 30}),
    );
    let answer = sandbox.hook(&call).unwrap();
    assert_eq!(
        answer.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["permissionDecision", "permissionDecisionReason"]
    );
    assert_eq!(answer["permissionDecision"], "deny");
    let reason = answer["permissionDecisionReason"].as_str().unwrap();
    assert!(
        reason.contains("§1 stands for: /home/user/project/src/components/widgets\n")
            && reason.contains("§2 stands for: /home/user/project/lib/components/widgets\n"),
        "{reason}"
    );
    assert!(sandbox.hook(&call).is_none());
    for (tool, args) in [
        ("view", json!({"path": "§1/file_3.tsx"})),
        ("grep", json!({"pattern": "widget", "paths": ["src", "§2"]})),
        ("glob", json!({"pattern": "§1/*.tsx"})),
        ("task", json!({"description": "look", "prompt": "Read §2."})),
    ] {
        let answer = sandbox.hook(&copilot_before("c1", tool, args)).unwrap();
        assert_eq!(answer["permissionDecision"], "deny", "{tool}");
        assert!(answer.get("modifiedArgs").is_none(), "{tool}");
    }
    // Text that goes into a file is left as the model wrote it, and so is
    // everything a tool steno does not know is given.
    for (tool, args) in [
        (
            "create",
            json!({"path": "/tmp/terms.md", "file_text": "As set out in §1 above."}),
        ),
        (
            "filesystem-write_file",
            json!({"path": "§1/terms.md", "content": "As set out in §1 above."}),
        ),
        ("write_bash", json!({"shellId": "1", "input": "see §1\n"})),
        ("sql", json!({"query": "select '§1'"})),
    ] {
        assert!(
            sandbox.hook(&copilot_before("c1", tool, args)).is_none(),
            "{tool}"
        );
    }

    // Quiet cases: a file that was read, a failed result, a failure event,
    // another session, the start and the end of a session.
    assert!(sandbox
        .hook(&copilot_after("c1", "view", &listing("src")))
        .is_none());
    let mut failed = copilot_after("c1", "bash", &listing("src"));
    failed["toolResult"]["resultType"] = json!("failure");
    assert!(sandbox.hook(&failed).is_none());
    assert!(sandbox
        .hook(&json!({"sessionId": "c1", "toolName": "bash", "toolArgs": {"command": "cat §1/a"}, "error": "exit 1"}))
        .is_none());
    assert!(sandbox
        .hook(&copilot_before(
            "c2",
            "bash",
            json!({"command": "cat §1/a"})
        ))
        .is_none());
    assert!(sandbox
        .hook(&json!({"sessionId": "c1", "source": "new", "initialPrompt": "hello"}))
        .is_none());
    assert!(sandbox
        .hook(&json!({"sessionId": "c1", "reason": "complete"}))
        .is_none());
    // No session named: nothing is packed, so no number is handed out twice.
    let mut nameless = copilot_after("c1", "bash", &listing("src"));
    nameless["sessionId"] = json!(12345);
    assert!(sandbox.hook(&nameless).is_none());
    nameless.as_object_mut().unwrap().remove("sessionId");
    assert!(sandbox.hook(&nameless).is_none());
}

/// The path of the program inside a bash line that init wrote.
#[cfg(unix)]
fn program_in_line(line: &str) -> &str {
    let rest = line.strip_prefix("if [ -x '").unwrap();
    &rest[..rest.find("' ]; then ").unwrap()]
}

#[test]
fn init_for_copilot_writes_a_hook_file_of_its_own_and_uninstall_deletes_it() {
    let sandbox = Sandbox::new("copilot-init");
    let file = sandbox.copilot_file();

    // --print shows the file and writes nothing.
    let out = sandbox.run(&["init", "--copilot", "--print"], "", &[]);
    assert!(out.status.success());
    let printed: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(!file.exists());

    let out = sandbox.run(&["init", "--copilot"], "", &[]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let written = read_json(&file);
    assert_eq!(written, printed);
    assert_eq!(written["version"], 1);
    let after = &written["hooks"]["postToolUse"][0];
    assert_eq!(after["type"], "command");
    assert_eq!(
        after["matcher"],
        "bash|read_bash|powershell|read_powershell|grep|rg|glob"
    );
    assert_eq!(after["timeoutSec"], 10);
    let before = &written["hooks"]["preToolUse"][0];
    assert_eq!(
        before["matcher"],
        "bash|powershell|view|create|edit|grep|glob|task"
    );
    for entry in [after, before] {
        let bash = entry["bash"].as_str().unwrap();
        assert!(
            bash.starts_with("if [ -x '") && bash.ends_with(" hook || true; fi"),
            "{bash}"
        );
        assert!(entry["powershell"].as_str().unwrap().ends_with("; exit 0"));
    }
    // Claude Code's settings are not touched.
    assert!(!sandbox.settings().exists());

    // A second run changes nothing.
    let again = sandbox.run(&["init", "--copilot"], "", &[]);
    assert!(String::from_utf8_lossy(&again.stdout).contains("Nothing to do"));
    assert_eq!(read_json(&file), written);

    // The line that init wrote runs under sh, packs, and cannot fail.
    #[cfg(unix)]
    {
        let line = after["bash"].as_str().unwrap();
        let run = |line: &str, input: &str| {
            let mut shell = Command::new("sh");
            shell
                .args(["-c", line])
                .env("STENO_CONFIG_DIR", sandbox.root.join("steno"))
                .env_remove("STENO_OFF")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            feed(start(&mut shell), input)
        };
        let event = copilot_after("c1", "bash", &listing("src")).to_string();
        let out = run(line, &event);
        assert!(out.status.success());
        let answer: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(answer["modifiedResult"]["textResultForLlm"].is_string());

        // Copilot refuses a tool call when a hook before it fails. So the
        // line must end well when the program is gone, when the input is no
        // event at all, and when the program itself fails.
        let program = program_in_line(line);
        let gone = line.replace(program, "/nowhere/deemuk");
        let out = run(&gone, &event);
        assert!(out.status.success());
        assert!(out.stdout.is_empty());
        assert!(run(line, "not json").status.success());

        let broken = sandbox.root.join("broken").join("deemuk");
        put_program(&broken, Some("#!/bin/sh\ncat >/dev/null\nexit 3\n"));
        let failing = line.replace(program, broken.to_str().unwrap());
        assert!(run(&failing, &event).status.success());
        // The same program without the guard is what Copilot would refuse on.
        let unguarded = failing.replace(" hook || true; fi", " hook; fi");
        assert_eq!(run(&unguarded, &event).status.code(), Some(3));
    }

    // Session files are kept while Claude Code's hooks still use them.
    let sessions = sandbox.root.join("steno").join("sessions");
    sandbox
        .hook(&copilot_after("c9", "bash", &listing("src")))
        .unwrap();
    assert!(sessions.join("c9.json").is_file());
    assert!(sandbox.run(&["init"], "", &[]).status.success());
    let out = sandbox.run(&["uninstall", "--copilot"], "", &[]);
    assert!(out.status.success());
    assert!(!file.exists());
    assert!(String::from_utf8_lossy(&out.stdout).contains("Kept the session files"));
    assert!(sessions.join("c9.json").is_file());
    // And the other way round, then both gone.
    assert!(sandbox
        .run(&["init", "--copilot"], "", &[])
        .status
        .success());
    let out = sandbox.run(&["uninstall"], "", &[]);
    assert!(String::from_utf8_lossy(&out.stdout).contains("Kept the session files"));
    assert!(sessions.join("c9.json").is_file());
    let out = sandbox.run(&["uninstall", "--copilot"], "", &[]);
    assert!(out.status.success());
    assert!(!file.exists());
    assert!(!sessions.exists());
    // Nothing left to remove is not an error.
    let out = sandbox.run(&["uninstall", "--copilot"], "", &[]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("No steno hook file"));
}

#[test]
fn a_copilot_hook_file_steno_did_not_write_or_someone_changed_is_left_alone() {
    let sandbox = Sandbox::new("copilot-theirs");
    let file = sandbox.copilot_file();
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let theirs = "{\"version\": 1, \"hooks\": {\"sessionStart\": [{\"type\": \"command\", \"bash\": \"./hello.sh\"}]}}\n";
    std::fs::write(&file, theirs).unwrap();

    let refused_and_left = |content: &str| {
        let out = sandbox.run(&["init", "--copilot"], "", &[]);
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("Nothing was changed"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), content);

        let out = sandbox.run(&["doctor", "--copilot"], "", &[]);
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stdout).contains("or was changed since"));

        let out = sandbox.run(&["uninstall", "--copilot"], "", &[]);
        assert!(out.status.success());
        assert!(String::from_utf8_lossy(&out.stdout).contains("left alone"));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), content);
    };
    refused_and_left(theirs);

    // A file steno wrote and someone then changed by hand is theirs too:
    // nothing they put in it is overwritten or deleted.
    std::fs::remove_file(&file).unwrap();
    assert!(sandbox
        .run(&["init", "--copilot"], "", &[])
        .status
        .success());
    let mut edited = read_json(&file);
    edited["hooks"]["preToolUse"][0]["powershell"] = json!("& C:/mine/guard.ps1");
    edited["mine"] = json!(true);
    let edited = serde_json::to_string_pretty(&edited).unwrap();
    std::fs::write(&file, &edited).unwrap();
    refused_and_left(&edited);
    // A changed file may still run the hook, so the sessions stay.
    sandbox
        .hook(&copilot_after("c1", "bash", &listing("src")))
        .unwrap();
    let out = sandbox.run(&["uninstall", "--copilot"], "", &[]);
    assert!(String::from_utf8_lossy(&out.stdout).contains("Kept the session files"));
    assert!(sandbox
        .root
        .join("steno")
        .join("sessions")
        .join("c1.json")
        .is_file());
}

#[test]
fn a_project_gets_its_copilot_hooks_at_the_top_of_the_repository() {
    let sandbox = Sandbox::new("copilot-project");
    let run_in = |folder: &Path, args: &[&str]| {
        let mut command = sandbox.command(args);
        command.current_dir(folder);
        feed(start(&mut command), "")
    };
    let hooks = |top: &Path| top.join(".github").join("hooks").join("steno.json");

    // Outside a repository that is the folder itself. This part needs a
    // temporary folder that is not inside a repository of its own, or the
    // file would go to the top of that one.
    let in_a_repository = sandbox
        .root
        .ancestors()
        .any(|above| above.join(".git").exists());
    if !in_a_repository {
        let alone = sandbox.root.join("alone");
        std::fs::create_dir_all(&alone).unwrap();
        assert!(run_in(&alone, &["init", "--copilot", "--project"])
            .status
            .success());
        assert_eq!(
            read_json(&hooks(&alone))["hooks"]
                .as_object()
                .unwrap()
                .len(),
            2
        );
        assert!(run_in(&alone, &["uninstall", "--copilot", "--project"])
            .status
            .success());
        assert!(!hooks(&alone).exists());
    }

    // Inside one, Copilot only reads the folder at the top, wherever it is
    // started. So that is where the file goes, and where it is found again.
    let repo = sandbox.root.join("repo");
    let deep = repo.join("sub").join("deep");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(&deep).unwrap();
    let out = run_in(&deep, &["init", "--copilot", "--project"]);
    assert!(out.status.success());
    assert!(hooks(&repo).is_file());
    assert!(!deep.join(".github").exists());

    // While the project's hooks are there, the sessions they use stay,
    // whichever assistant is taken out and from wherever in the repository.
    sandbox
        .hook(&copilot_after("live", "bash", &listing("src")))
        .unwrap();
    let sessions = sandbox.root.join("steno").join("sessions");
    for args in [&["uninstall"][..], &["uninstall", "--copilot"][..]] {
        let out = run_in(&deep, args);
        assert!(out.status.success());
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("Kept the session files"),
            "{args:?}"
        );
        assert!(sessions.join("live.json").is_file());
    }
    let out = run_in(&repo, &["uninstall", "--copilot", "--project"]);
    assert!(out.status.success());
    assert!(!hooks(&repo).exists());
    assert!(!sessions.exists());
}

#[test]
fn doctor_reports_on_the_copilot_setup() {
    let sandbox = Sandbox::new("copilot-doctor");
    let missing = sandbox.run(&["doctor", "--copilot"], "", &[]);
    assert!(!missing.status.success());
    let text = String::from_utf8_lossy(&missing.stdout).to_string();
    assert!(
        text.contains("is not there. Run: deemuk init --copilot"),
        "{text}"
    );

    sandbox.run(&["init", "--copilot"], "", &[]);
    let text =
        String::from_utf8_lossy(&sandbox.run(&["doctor", "--copilot"], "", &[]).stdout).to_string();
    assert!(text.contains("both hooks are set up in"), "{text}");
    for check in [
        "a sample listing packs and restores exactly",
        "a call with an alias in it is stopped, and the model is told what the alias stands for",
        "the same call sent again runs as it is: nothing is ever rewritten",
    ] {
        assert!(text.contains(&format!("ok      {check}")), "{text}");
    }

    // With Copilot CLI on the PATH a good setup ends well, whatever its
    // version line looks like.
    #[cfg(unix)]
    {
        let bin = sandbox.root.join("bin");
        let path = format!(
            "{}:{}",
            bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        for (line, shown) in [
            (
                "GitHub Copilot CLI 1.0.129.",
                "ok      GitHub Copilot CLI 1.0.129 ",
            ),
            (
                "GitHub Copilot CLI 1.0.130-0.",
                "ok      GitHub Copilot CLI 1.0.130 ",
            ),
            (
                "GitHub Copilot CLI, newest",
                "note    could not read a version number",
            ),
        ] {
            put_program(
                &bin.join("copilot"),
                Some(&format!("#!/bin/sh\necho '{line}'\n")),
            );
            let out = sandbox.run(&["doctor", "--copilot"], "", &[("PATH", &path)]);
            let text = String::from_utf8_lossy(&out.stdout).to_string();
            assert!(text.contains(shown), "{line}: {text}");
            assert!(out.status.success(), "{line}: {text}");
        }
    }

    // A file that points at a copy of the program that is gone.
    let file = sandbox.copilot_file();
    let moved = std::fs::read_to_string(&file)
        .unwrap()
        .replace("deemuk", "elsewhere/deemuk");
    std::fs::write(&file, moved).unwrap();
    let text =
        String::from_utf8_lossy(&sandbox.run(&["doctor", "--copilot"], "", &[]).stdout).to_string();
    assert!(
        text.contains("points to a program that is not there"),
        "{text}"
    );
}

/// The PowerShell line of the hook file, run the way a shell on Windows
/// runs a line: the program is in a folder whose name has a space and a
/// typographic apostrophe, which PowerShell reads as a quote.
#[cfg(windows)]
#[test]
fn the_powershell_line_init_writes_runs_and_cannot_fail() {
    let sandbox = Sandbox::new("powershell");
    let program = sandbox.root.join("Tom\u{2019}s tools").join("deemuk.exe");
    put_program(&program, None);
    let init = sandbox.command(&["init", "--copilot"]);
    let out = finish(
        Command::new(&program)
            .args(["init", "--copilot"])
            .current_dir(&sandbox.root)
            .envs(init.get_envs().filter_map(|(k, v)| Some((k, v?)))),
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let written = read_json(&sandbox.copilot_file());
    let line = written["hooks"]["preToolUse"][0]["powershell"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        line.contains("Tom\u{2019}\u{2019}s tools/deemuk.exe"),
        "{line}"
    );

    let packs = copilot_after("p1", "powershell", &listing("src")).to_string();
    let mut ran = 0;
    for shell in ["powershell", "pwsh"] {
        let run = |line: &str, input: &str| -> Option<Output> {
            let mut command = Command::new(shell);
            command
                .args(["-NoProfile", "-NonInteractive", "-Command", line])
                .env("STENO_CONFIG_DIR", sandbox.root.join("steno"))
                .env_remove("STENO_OFF")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let child = {
                let _guard = PROGRAMS.read().unwrap_or_else(|e| e.into_inner());
                command.spawn().ok()?
            };
            Some(feed(child, input))
        };
        let Some(out) = run(&line, &packs) else {
            continue;
        };
        ran += 1;
        let complaint = String::from_utf8_lossy(&out.stderr).to_string();
        assert!(out.status.success(), "{shell}: {complaint}");
        let answer: Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("{shell}: {e}: {complaint}"));
        let packed = answer["modifiedResult"]["textResultForLlm"]
            .as_str()
            .unwrap();
        assert_eq!(
            steno::pack::unpack(packed).unwrap(),
            listing("src"),
            "{shell}"
        );

        // The program gone, or input that is no event: the line still ends
        // well, because Copilot refuses a tool call when a hook fails.
        let gone = line.replace("deemuk.exe", "deemuk-gone.exe");
        let out = run(&gone, &packs).unwrap();
        assert!(out.status.success(), "{shell}");
        assert!(out.stdout.is_empty(), "{shell}");
        assert!(run(&line, "not json").unwrap().status.success(), "{shell}");
    }
    assert!(ran > 0, "no PowerShell to run the line with");
}
