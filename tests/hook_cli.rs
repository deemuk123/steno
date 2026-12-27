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

    fn run(&self, args: &[&str], input: &str, extra: &[(&str, &str)]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_deemuk"));
        command
            .args(args)
            .env("STENO_CONFIG_DIR", self.root.join("steno"))
            .env("CLAUDE_CONFIG_DIR", self.root.join("assistant"))
            .env_remove("STENO_OFF")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in extra {
            command.env(key, value);
        }
        let mut child = command.spawn().expect("the binary starts");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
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
    assert_eq!(settings["hooks"]["PreToolUse"][0]["matcher"], "*");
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
