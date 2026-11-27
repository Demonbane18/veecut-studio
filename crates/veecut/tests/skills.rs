use std::process::Command;

use serde_json::json;
use veecut_engine::ops::{self, Op};
use veecut_engine::project::{Canvas, PROJECT_FILE, Project, VideoKind};

#[test]
fn skills_apply_resolves_image_slots_from_the_invocation_directory() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("workspace");
    let cwd = temp.path().join("pictures");
    std::fs::create_dir(&cwd).unwrap();
    for name in ["a.png", "b.png"] {
        image::RgbImage::new(16, 16).save(cwd.join(name)).unwrap();
    }
    std::fs::create_dir_all(root.join(".veecut")).unwrap();
    std::fs::write(root.join(".veecut/workspace.toml"), "version = 1\n").unwrap();
    let skill = root.join(".agents/skills/slot-test");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "---\nname: slot-test\n---\n").unwrap();
    std::fs::write(
        skill.join("veecut.toml"),
        r#"schema = 2
[slots.pictures]
kind = "images"
[templates.card]
span = 1.0
track = "cards"
[[templates.card.layers]]
type = "clip"
asset = "{pictures}"
[[triggers]]
on = "interval"
seconds = 1.0
max = 2
template = "card"
"#,
    )
    .unwrap();
    let dir = root.join("projects/demo");
    let file = dir.join(PROJECT_FILE);
    let mut project = Project::new("Demo", VideoKind::default(), Canvas::vertical());
    project.assets.push(
        serde_json::from_value(json!({
            "id": "source", "path": "source.mp4", "kind": "video", "role": "source",
            "duration": 3.0, "width": 1080, "height": 1920, "fps": 30.0, "has_audio": false
        }))
        .unwrap(),
    );
    let clip: Op = serde_json::from_value(json!({
        "op": "add_clip", "asset": "source", "duration": 3.0
    }))
    .unwrap();
    ops::apply(&mut project, &clip).unwrap();
    project.save(&file).unwrap();
    let before = std::fs::read(&file).unwrap();
    let run = |slot| {
        Command::new(env!("CARGO_BIN_EXE_veecut"))
            .current_dir(&cwd)
            .arg("--workspace")
            .arg(&root)
            .args(["-p", "demo", "skills", "apply", "slot-test", "--slot", slot])
            .output()
            .unwrap()
    };

    let out = run("pictures=a.png,b.png,missing.png");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{stderr}");
    assert!(stderr.contains("image slot \"pictures\""), "{stderr}");
    assert!(
        stderr.contains("missing.png") && stderr.contains("file not found"),
        "{stderr}"
    );
    assert_eq!(std::fs::read(&file).unwrap(), before);

    let out = run("pictures=a.png,b.png");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let applied = Project::load(&file).unwrap();
    let track = applied.tracks.iter().find(|t| t.name == "cards").unwrap();
    assert_eq!(track.items.len(), 2);
    for (item, name) in track.items.iter().zip(["a.png", "b.png"]) {
        let asset = applied.asset(&item.clip().unwrap().asset).unwrap();
        assert_eq!(
            applied.asset_path(&dir, asset).canonicalize().unwrap(),
            cwd.join(name).canonicalize().unwrap()
        );
    }
}
