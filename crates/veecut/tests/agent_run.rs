//! What a command refuses when an agent runs it. VeeCut marks the agents it starts.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};
use veecut_engine::agent::AGENT_RUN_ENV;
use veecut_engine::ops::{self, Op};
use veecut_engine::project::{Canvas, PROJECT_FILE, Project, VideoKind};

/// A workspace and a VeeCut home that never asks the network for the skills catalog.
fn setup() -> (tempfile::TempDir, std::path::PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    std::fs::create_dir_all(root.join(".veecut")).unwrap();
    std::fs::write(root.join(".veecut/workspace.toml"), "version = 1\n").unwrap();
    std::fs::create_dir(temp.path().join("home")).unwrap();
    std::fs::write(
        temp.path().join("home/config.toml"),
        "[skills]\nauto_sync_hours = 0\n",
    )
    .unwrap();
    (temp, root)
}

fn command(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_veecut"));
    command
        .arg("--workspace")
        .arg(root)
        .current_dir(root)
        .env("VEECUT_HOME", root.with_file_name("home"))
        // Never the real one, which spends money. A test that needs a CLI writes a fake here.
        .env("VEECUT_HIGGSFIELD", root.with_file_name("higgsfield"))
        .env_remove(AGENT_RUN_ENV);
    command
}

/// `veecut --workspace ROOT ARGS`, run by an agent or by a person.
fn veecut(root: &Path, agent: bool, args: &[&str]) -> Output {
    let mut command = command(root);
    command.args(args).stdin(Stdio::null());
    if agent {
        command.env(AGENT_RUN_ENV, "1");
    }
    command.output().unwrap()
}

/// The result of one tool call to `veecut mcp`, started like the agents that pass no environment.
fn mcp(root: &Path, tool: &str, arguments: &Value) -> Value {
    let mut server = command(root)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let request = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": tool, "arguments": arguments },
    });
    writeln!(server.stdin.take().unwrap(), "{request}").unwrap();
    let reply: Value = serde_json::from_slice(&server.wait_with_output().unwrap().stdout).unwrap();
    reply["result"].clone()
}

fn refused(out: &Output, why: &str) {
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "not refused: {stderr}");
    assert!(stderr.contains(why), "{stderr}");
}

#[cfg(unix)]
#[test]
fn an_agent_uses_higgsfield_once_connected_and_spends_only_when_the_user_lets_it() {
    use std::os::unix::fs::PermissionsExt;
    let (temp, root) = setup();
    let fake = temp.path().join("higgsfield");
    std::fs::write(
        &fake,
        r#"#!/bin/sh
printf '%s %s agent=%s\n' "$1" "$2" "${VEECUT_AGENT_RUN:-}" >> "${0%/*}/calls"
case "$1 $2" in
  'model list') printf '%s\n' '[{"job_set_type":"gpt_image_2_6","name":"GPT Image"}]' ;;
  'account status') printf '%s\n' '{"subscription_plan_type":"plus","credits":12}' ;;
  'model get') printf '%s\n' '{"job_type":"gpt_image_2_6","display_name":"GPT Image","type":"image","params":[{"name":"prompt","type":"string","required":true}]}' ;;
  'generate cost') printf '%s\n' '{"credits":0.75}' ;;
  'generate create') printf '%s\n' '["job-1"]' ;;
  'generate wait') printf '%s\n' '{"status":"queued"}' ;;
  *) exit 91 ;;
esac
"#,
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
    let calls = || std::fs::read_to_string(temp.path().join("calls")).unwrap_or_default();
    let paid = ["generate", "picture", "--prompt", "a paper boat", "--yes"];
    let job = json!({"media": "image", "prompt": "a paper boat"});
    let mut paid_job = job.clone();
    paid_job["credits"] = 0.75.into();
    let text = |result: &Value| result["content"][0]["text"].as_str().unwrap().to_string();
    let price = ["generate", "picture", "--prompt", "a paper boat", "--cost"];

    // Until the person connects it, an agent sends it nothing, not even a prompt to price.
    let why = "Higgsfield is not connected";
    refused(&veecut(&root, true, &price), why);
    refused(&veecut(&root, true, &paid), why);
    refused(&veecut(&root, true, &["connect", "higgsfield"]), "connect");
    let result = mcp(&root, "generate_quote", &job);
    assert!(text(&result).contains(why), "{result}");
    let status = mcp(&root, "higgsfield_status", &json!({}));
    assert_eq!(status["structuredContent"]["status"], "not_connected");
    assert!(veecut(&root, false, &["doctor"]).status.success());
    assert_eq!(calls(), "");

    let connected = veecut(&root, false, &["connect", "higgsfield"]);
    assert!(connected.status.success(), "{connected:?}");
    std::fs::remove_file(temp.path().join("calls")).unwrap();

    let why = "Agents may not spend Higgsfield credits";
    refused(&veecut(&root, true, &paid), why);
    refused(
        &veecut(&root, true, &["edit", "--generate-pictures", "--yes"]),
        why,
    );
    let result = mcp(&root, "generate", &paid_job);
    assert_eq!(result["isError"], true, "{result}");
    assert!(text(&result).contains(why), "{result}");
    assert_eq!(calls(), "");

    // Prices stay open to agents. This one also shows that `veecut mcp` counts as an agent.
    let quote = mcp(&root, "generate_quote", &job);
    assert!(text(&quote).starts_with("0.75 credits. Agents may not spend"));
    assert!(calls().ends_with("generate cost agent=1\n"), "{}", calls());
    let mut elsewhere = price.to_vec();
    let private = temp.path().join("private.png");
    std::fs::write(&private, b"\x89PNG\r\n\x1a\n0000000000").unwrap();
    elsewhere.extend(["--image", private.to_str().unwrap()]);
    refused(&veecut(&root, true, &elsewhere), "inside the workspace");

    std::fs::write(
        temp.path().join("home/config.toml"),
        "[skills]\nauto_sync_hours = 0\n[higgsfield]\nconnected = true\nagents_may_spend = true\n",
    )
    .unwrap();
    let result = mcp(&root, "generate", &paid_job);
    assert_eq!(result["structuredContent"]["job_id"], "job-1", "{result}");
    assert!(veecut(&root, true, &paid).status.success());
    assert_eq!(calls().matches("generate create").count(), 2);

    assert!(
        veecut(&root, false, &["disconnect", "higgsfield"])
            .status
            .success()
    );
    refused(&veecut(&root, true, &price), "Higgsfield is not connected");
}

#[test]
fn check_frames_are_png_and_agents_name_files_inside_the_workspace() {
    let (temp, root) = setup();
    let mut project = Project::new("Titles", VideoKind::default(), Canvas::new(90, 160));
    let title = json!({"op": "add_text", "text": "Hello", "start": 0.0, "duration": 1.0});
    ops::apply(&mut project, &serde_json::from_value::<Op>(title).unwrap()).unwrap();
    project
        .save(&root.join("projects/titles").join(PROJECT_FILE))
        .unwrap();
    let path = |name: &str| temp.path().join(name).to_str().unwrap().to_string();
    let (notes, picture, video) = (path("notes.txt"), path("frame.png"), path("cut.mp4"));
    std::fs::write(&notes, "mine").unwrap();

    for command in ["frame", "frames"] {
        refused(
            &veecut(&root, false, &[command, "--out", &notes]),
            "must end in .png",
        );
    }
    for args in [
        ["frame", "--out", &notes].as_slice(),
        &["frame", "--out", &picture],
        &["frames", "--out", &picture],
        &["render", "--out", &video],
        &["edit", "--kind", "promo", "--copy", &notes],
    ] {
        refused(&veecut(&root, true, args), "outside this workspace");
    }
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), "mine");
    assert!(!Path::new(&picture).exists() && !Path::new(&video).exists());

    // An agent may choose a place in the workspace, and a person any place.
    for (agent, out) in [(true, path("workspace/frame.png")), (false, picture)] {
        let made = veecut(&root, agent, &["frame", "--out", &out]);
        assert!(
            made.status.success(),
            "{}",
            String::from_utf8_lossy(&made.stderr)
        );
        assert!(Path::new(&out).is_file());
    }
}

#[test]
fn an_agent_cannot_change_the_installed_skills() {
    let (temp, root) = setup();
    let source = temp.path().join("community");
    let installed = root.join(".agents/skills");
    for dir in [&source, &installed.join("kept")] {
        std::fs::create_dir_all(dir).unwrap();
        let name = dir.file_name().unwrap().to_str().unwrap();
        std::fs::write(dir.join("SKILL.md"), format!("---\nname: {name}\n---\n")).unwrap();
    }
    let source = source.to_str().unwrap();
    for args in [
        &["skills", "add", source][..],
        &["skills", "install", "owner/repo", "--force"],
        &["skills", "update"],
        &["skills", "remove", "kept"],
    ] {
        refused(
            &veecut(&root, true, args),
            &format!(
                "`veecut skills {}` does not run inside an agent run",
                args[1]
            ),
        );
    }
    assert!(!installed.join("community").exists());
    assert!(installed.join("kept/SKILL.md").is_file());
    // The same commands are a person's to run.
    assert!(
        veecut(&root, false, &["skills", "add", source])
            .status
            .success()
    );
    assert!(installed.join("community/SKILL.md").is_file());
}
