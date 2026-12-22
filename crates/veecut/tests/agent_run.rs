//! What a command refuses when an agent runs it. VeeCut marks the agents it starts.

use std::path::Path;
use std::process::{Command, Output, Stdio};

use veecut_engine::agent::AGENT_RUN_ENV;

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

/// `veecut --workspace ROOT ARGS`, run by an agent or by a person.
fn veecut(root: &Path, agent: bool, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_veecut"));
    command
        .arg("--workspace")
        .arg(root)
        .args(args)
        .current_dir(root)
        .env("VEECUT_HOME", root.with_file_name("home"))
        .env_remove(AGENT_RUN_ENV)
        .stdin(Stdio::null());
    if agent {
        command.env(AGENT_RUN_ENV, "1");
    }
    command.output().unwrap()
}

fn refused(out: &Output, why: &str) {
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "not refused: {stderr}");
    assert!(stderr.contains(why), "{stderr}");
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
