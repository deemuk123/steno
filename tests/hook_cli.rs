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

    /// The command with the sandbox's folders in place of the real ones. It
    /// runs inside the sandbox too, so that a `.claude` folder of the
    /// checkout it was built from is never looked at.
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_deemuk"));
        command
            .args(args)
            .current_dir(&self.root)
            .env("STENO_CONFIG_DIR", self.root.join("steno"))
            .env("CLAUDE_CONFIG_DIR", self.root.join("assistant"))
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
        feed(command.spawn().expect("the binary starts"), input)
    }

    /// Sends one event to the hook and returns what it printed, parsed.
    fn hook(&self, event: &Value) -> Option<Value> {
        let out = self.run(&["hook"], &event.to_string(), &[]);
        assert!(out.status.success(), "the hook never fails a tool call");
        assert!(out.stderr.is_empty(), "the hook is quiet");
        let text = String::from_utf8(out.stdout).unwrap();
        (!text.trim().is_empty())
            .then(|| serde_json::from_str(&text).expect("the hook prints JSON"))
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

#[test]
fn an_alias_copied_into_a_later_tool_call_is_written_out() {
    let sandbox = Sandbox::new("expand");
    sandbox.hook(&after_bash("s1", &listing("src"))).unwrap();

    let answer = sandbox
        .hook(&before(
            "s1",
            "Bash",
            json!({"command": "cat §1/file_3.tsx; wc -l §1/file_4.tsx", "timeout": 5000}),
        ))
        .expect("the command used an alias");
    let output = &answer["hookSpecificOutput"];
    assert_eq!(output["hookEventName"], "PreToolUse");
    // No permission decision: the changed input goes through the normal checks.
    assert!(output.get("permissionDecision").is_none());
    assert_eq!(
        output["updatedInput"],
        json!({
            "command": "cat /home/user/project/src/components/widgets/file_3.tsx; wc -l /home/user/project/src/components/widgets/file_4.tsx",
            "timeout": 5000
        })
    );

    // The note that goes with a command is not a command and stays as it is.
    let answer = sandbox
        .hook(&before(
            "s1",
            "Bash",
            json!({"command": "ls §1", "description": "List §1"}),
        ))
        .unwrap();
    assert_eq!(
        answer["hookSpecificOutput"]["updatedInput"],
        json!({"command": "ls /home/user/project/src/components/widgets", "description": "List §1"})
    );

    // For a tool that writes into a file, the path is written out and the
    // text that goes into the file is left exactly as the model wrote it.
    let answer = sandbox
        .hook(&before(
            "s1",
            "Edit",
            json!({"file_path": "§1/file_5.tsx", "old_string": "a", "new_string": "see §1"}),
        ))
        .unwrap();
    assert_eq!(
        answer["hookSpecificOutput"]["updatedInput"],
        json!({
            "file_path": "/home/user/project/src/components/widgets/file_5.tsx",
            "old_string": "a",
            "new_string": "see §1"
        })
    );
    assert!(sandbox
        .hook(&before(
            "s1",
            "Write",
            json!({"file_path": "/tmp/terms.md", "content": "As set out in §1 above."})
        ))
        .is_none());

    // A tool steno does not know is left alone whole: it may write its text
    // into a file, or do anything else with it.
    for (tool, input) in [
        (
            "mcp__filesystem__write_file",
            json!({"path": "§1/terms.md", "content": "As set out in §1 above."}),
        ),
        (
            "mcp__github__create_or_update_file",
            json!({"path": "docs/terms.md", "content": "See §1."}),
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
fn a_command_is_stopped_when_writing_an_alias_out_would_change_it() {
    let sandbox = Sandbox::new("refuse");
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
    let plain = listing("src");
    for (output, legend) in [
        (
            &spaced,
            "\n§1=/Users/me/Library/Application Support/My App/cache/objects\n",
        ),
        (
            &code,
            "\n§2=./build/$(id>pwned)/out;x/`whoami`/'q'/objects/deeply/nested\n",
        ),
        (&plain, "\n§3=/home/user/project/src/components/widgets\n"),
    ] {
        let answer = sandbox.hook(&after_bash("s1", output)).unwrap();
        let packed = answer["hookSpecificOutput"]["updatedToolOutput"]["stdout"]
            .as_str()
            .unwrap();
        assert!(packed.contains(legend), "{packed}");
    }

    for (command, alias, text) in [
        (
            "rm -rf §1/entry_3.bin",
            "§1 stands for",
            "/Users/me/Library/Application Support/My App/cache/objects",
        ),
        (
            "ls -la §2/entry_3.o && ls §3",
            "§2 stands for",
            "./build/$(id>pwned)/out;x/`whoami`/'q'/objects/deeply/nested",
        ),
        (
            "cd §3;2to3 -w .",
            "§3; in front of a digit",
            "/home/user/project/src/components/widgets",
        ),
    ] {
        let answer = sandbox
            .hook(&before("s1", "Bash", json!({"command": command})))
            .expect("the command is answered");
        let output = &answer["hookSpecificOutput"];
        assert_eq!(output["hookEventName"], "PreToolUse");
        assert_eq!(output["permissionDecision"], "deny", "{command}");
        assert!(output.get("updatedInput").is_none(), "{command}");
        let reason = output["permissionDecisionReason"].as_str().unwrap();
        assert!(reason.contains(alias), "{reason}");
        assert!(reason.contains(text), "{reason}");
    }

    // The same aliases are fine where no shell reads them, and an alias of
    // plain characters is fine in a command.
    let answer = sandbox
        .hook(&before(
            "s1",
            "Read",
            json!({"file_path": "§1/entry_3.bin"}),
        ))
        .unwrap();
    assert_eq!(
        answer["hookSpecificOutput"]["updatedInput"]["file_path"],
        "/Users/me/Library/Application Support/My App/cache/objects/entry_3.bin"
    );
    let answer = sandbox
        .hook(&before(
            "s1",
            "Bash",
            json!({"command": "ls §3; echo done"}),
        ))
        .unwrap();
    assert_eq!(
        answer["hookSpecificOutput"]["updatedInput"]["command"],
        "ls /home/user/project/src/components/widgets; echo done"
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
    let answer = sandbox
        .hook(&before("s1", "Bash", json!({"command": "diff §1/a §2/a"})))
        .unwrap();
    assert_eq!(
        answer["hookSpecificOutput"]["updatedInput"]["command"],
        "diff /home/user/project/src/components/widgets/a /home/user/project/lib/components/widgets/a"
    );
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
        text.contains("an alias copied into a command is written out in full"),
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
    assert!(sandbox.run(&["init"], "", &[]).status.success());
    sandbox.hook(&after_bash("s1", &listing("src"))).unwrap();
    for args in [&["doctor"][..], &["init"][..], &["uninstall"][..]] {
        // Standard output is a pipe nobody reads from, as in `... | true`.
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let mut command = sandbox.command(args);
        command.stdout(writer);
        let out = feed(command.spawn().unwrap(), "");
        let complaint = String::from_utf8_lossy(&out.stderr).to_string();
        assert!(!complaint.contains("panicked"), "{args:?}: {complaint}");
        assert_ne!(out.status.code(), Some(101), "{args:?}");
    }
    // The uninstall did all of its work without anyone watching.
    assert!(read_json(&sandbox.settings()).get("hooks").is_none());
    assert!(!sandbox.root.join("steno").join("sessions").exists());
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
    use std::os::unix::fs::PermissionsExt;
    let sandbox = Sandbox::new("places");
    for folder in [
        "plain",
        "a user's $HOME $(touch pwned)",
        "we\\ird `touch pwned` \"q\"",
    ] {
        let bin = sandbox.root.join(folder);
        std::fs::create_dir_all(&bin).unwrap();
        let program = bin.join("deemuk");
        std::fs::copy(env!("CARGO_BIN_EXE_deemuk"), &program).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();

        let init = sandbox.command(&["init"]);
        let init = Command::new(&program)
            .args(["init"])
            .current_dir(&sandbox.root)
            .envs(init.get_envs().filter_map(|(k, v)| Some((k, v?))))
            .output()
            .unwrap();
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
            shell.spawn().unwrap(),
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
    std::fs::copy(env!("CARGO_BIN_EXE_deemuk"), &renamed).unwrap();
    std::fs::set_permissions(&renamed, std::fs::Permissions::from_mode(0o755)).unwrap();
    let before = std::fs::read_to_string(sandbox.settings()).unwrap();
    let out = Command::new(&renamed)
        .args(["init"])
        .current_dir(&sandbox.root)
        .env("CLAUDE_CONFIG_DIR", sandbox.root.join("assistant"))
        .env("STENO_CONFIG_DIR", sandbox.root.join("steno"))
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("Nothing was changed"));
    assert_eq!(std::fs::read_to_string(sandbox.settings()).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn doctor_ends_well_on_a_good_setup_whatever_the_version_line_looks_like() {
    use std::os::unix::fs::PermissionsExt;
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
        let script = bin.join("claude");
        std::fs::write(&script, format!("#!/bin/sh\necho '{line}'\n")).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let out = sandbox.run(&["doctor"], "", &[("PATH", &path)]);
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        assert!(text.contains(shown), "{line}: {text}");
        assert_eq!(out.status.success(), good, "{line}: {text}");
        assert!(
            text.contains("a command is stopped, not changed, when the alias in it has a space"),
            "{text}"
        );
    }
}
