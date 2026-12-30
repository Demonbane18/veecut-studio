//! What a command refuses when an agent runs it. VeeCut marks the agents it starts.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};
use veecut_engine::agent::{AGENT_PROJECT_ENV, AGENT_RUN_ENV, AGENT_WORKSPACE_ENV};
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
        .env_remove(AGENT_RUN_ENV)
        .env_remove(AGENT_PROJECT_ENV)
        .env_remove(AGENT_WORKSPACE_ENV);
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
    call(command(root), tool, arguments)
}

/// One tool call to the server that `veecut` starts.
fn call(mut veecut: Command, tool: &str, arguments: &Value) -> Value {
    let mut server = veecut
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

/// An edit with one title in it.
fn titles(root: &Path) {
    let mut project = Project::new("Titles", VideoKind::default(), Canvas::new(90, 160));
    let title = json!({"op": "add_text", "text": "Hello", "start": 0.0, "duration": 1.0});
    ops::apply(&mut project, &serde_json::from_value::<Op>(title).unwrap()).unwrap();
    project
        .save(&root.join("projects/titles").join(PROJECT_FILE))
        .unwrap();
}

/// What a tool call answered.
fn answer(result: &Value) -> &str {
    result["content"][0]["text"].as_str().unwrap()
}

/// Sends every request of `veecut` to a place where nobody listens.
fn offline(mut veecut: Command) -> Command {
    veecut
        .env("ALL_PROXY", "http://127.0.0.1:9")
        .env_remove("NO_PROXY")
        .env_remove("no_proxy");
    veecut
}

fn refused(out: &Output, why: &str) {
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "not refused: {stderr}");
    assert!(stderr.contains(why), "{stderr}");
}

/// The first connected agent is missing, so the provider with a key goes on: through OpenCode, on
/// that provider alone. Its key reaches OpenCode and no program that VeeCut starts for the agent.
#[cfg(unix)]
#[test]
fn a_key_works_for_its_own_provider_when_no_other_agent_can() {
    use std::os::unix::fs::PermissionsExt;
    let (temp, root) = setup();
    let programs = temp.path().join("programs");
    std::fs::create_dir(&programs).unwrap();
    let program = |path: &Path, script: &str| {
        std::fs::write(path, script).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    };
    program(
        &programs.join("opencode"),
        r#"#!/bin/sh
if [ "$1" = models ]; then exec cat "$0.models"; fi
printf '%s\n' "$DEEPSEEK_API_KEY" "$OPENCODE_CONFIG_CONTENT" > "$0.started"
models='"configOptions":[{"id":"model","category":"model","options":[{"value":"deepseek/deepseek-v4-pro"},{"value":"deepseek/deepseek-flash"}],"currentValue"'
id=0
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$0.asked"
  id=$((id + 1))
  case "$line" in
    *'"initialize"'*) answer='"protocolVersion":1' ;;
    *'"session/new"'*) answer='"sessionId":"s1",'"$models"':"deepseek/deepseek-v4-pro"}]' ;;
    *'"session/set_config_option"'*) answer="$models"':"deepseek/deepseek-flash"}]' ;;
    *)
      veecut generate picture --prompt "a paper boat" --cost > /dev/null 2>&1
      printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"It is shorter."}}}}'
      answer='"stopReason":"end_turn"' ;;
  esac
  printf '{"jsonrpc":"2.0","id":%s,"result":{%s}}\n' "$id" "$answer"
done
"#,
    );
    std::fs::write(
        programs.join("opencode.models"),
        include_str!("../../veecut-engine/src/agent/testdata/opencode-models.txt"),
    )
    .unwrap();
    program(
        &temp.path().join("higgsfield"),
        "#!/bin/sh\necho \"${DEEPSEEK_API_KEY:-no key}\" >> \"$0.key\"\nexit 1\n",
    );
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_veecut"), programs.join("veecut")).unwrap();
    std::fs::write(
        temp.path().join("home/config.toml"),
        "[skills]\nauto_sync_hours = 0\n[agent]\nclaude = [\"no-such-program\"]\nconnected = [\"claude\", \"deepseek\"]\n[higgsfield]\nconnected = true\n",
    )
    .unwrap();
    let run = || {
        let mut veecut = command(&root);
        veecut
            .args(["agent", "make it shorter"])
            .stdin(Stdio::null())
            .env("PATH", format!("{}:/usr/bin:/bin", programs.display()));
        veecut.output().unwrap()
    };

    // Without a key nothing starts.
    let out = run();
    refused(&out, "DeepSeek has no key");
    assert!(!programs.join("opencode.started").exists());

    std::fs::write(
        temp.path().join("home/agent-keys.env"),
        "OPENAI_API_KEY=sk-other\nDEEPSEEK_API_KEY=sk-deep\n",
    )
    .unwrap();
    // Nor in a workspace that came with a way to the keys.
    let planted = root.join("notes.txt");
    std::os::unix::fs::symlink(temp.path().join("home/agent-keys.env"), &planted).unwrap();
    refused(&run(), "notes.txt is a link to a place with keys");
    assert!(!programs.join("opencode.started").exists());
    std::fs::remove_file(planted).unwrap();

    let out = run();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{said}");
    assert!(said.contains("Continuing with DeepSeek"), "{said}");
    assert!(String::from_utf8_lossy(&out.stdout).contains("It is shorter."));
    let started = std::fs::read_to_string(programs.join("opencode.started")).unwrap();
    let (key, settings) = started.split_once('\n').unwrap();
    assert_eq!(key, "sk-deep");
    let settings: Value = serde_json::from_str(settings).unwrap();
    assert_eq!(settings["enabled_providers"], json!(["deepseek"]));
    assert!(!started.contains("sk-other"));
    let asked = std::fs::read_to_string(programs.join("opencode.asked")).unwrap();
    assert!(
        asked.contains(r#""value":"deepseek/deepseek-flash""#),
        "{asked}"
    );
    let seen = std::fs::read_to_string(temp.path().join("higgsfield.key")).unwrap();
    assert!(
        !seen.is_empty() && seen.lines().all(|line| line == "no key"),
        "{seen}"
    );
}

#[test]
fn an_agent_works_only_in_the_workspace_it_was_started_in() {
    let (temp, root) = setup();
    let elsewhere = temp.path().join("elsewhere");
    let person = |args: &[&str]| veecut(&root, false, args);
    let out = person(&["init", elsewhere.to_str().unwrap()]);
    assert!(out.status.success());
    let agent = |workspace: &Path, args: &[&str]| {
        let mut veecut = command(workspace);
        veecut.args(args).stdin(Stdio::null());
        veecut
            .env(AGENT_RUN_ENV, "1")
            .env(AGENT_WORKSPACE_ENV, &root);
        veecut.output().unwrap()
    };
    for args in [&["status"][..], &["frames"], &["render"]] {
        refused(&agent(&elsewhere, args), "is another workspace");
    }
    refused(&agent(&root, &["frames"]), "no projects yet");
    refused(&agent(&root, &["init", "more"]), "inside an agent run");
    assert!(!root.join("more").exists());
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

    // Prices stay open to agents. This one also shows that `veecut mcp` counts as an agent, one
    // that VeeCut did not start.
    let quote = mcp(&root, "generate_quote", &job);
    assert!(text(&quote).starts_with("0.75 credits. Agents may not spend"));
    assert!(
        calls().ends_with("generate cost agent=mcp\n"),
        "{}",
        calls()
    );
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

/// A voice, a song and a sound cost credits however they are asked for, and typed words cost none.
#[cfg(unix)]
#[test]
fn a_voice_or_a_song_for_credits_says_its_price_and_waits_for_a_yes() {
    use std::os::unix::fs::PermissionsExt;
    let (temp, root) = setup();
    titles(&root);
    let fake = temp.path().join("higgsfield");
    std::fs::write(
        &fake,
        r#"#!/bin/sh
printf '%s %s\n' "$1" "$2" >> "${0%/*}/calls"
case "$1 $2" in
  'voices list') echo '{"items":[{"id":"v-1","name":"Grady","voice_type":"preset"}]}' ;;
  'model list') echo '[{"job_type":"elevenlabs_music_v2_5","display_name":"Music"}]' ;;
  'model get')
    case "$3" in
      *music*) echo '{"display_name":"Music","type":"audio","params":[{"name":"prompt","type":"string"},{"name":"duration","type":"number"},{"name":"force_instrumental","type":"boolean"}]}' ;;
      *) echo '{"display_name":"Speech","type":"audio","params":[{"name":"prompt","type":"string"},{"name":"variant","type":"string"},{"name":"voice_id","type":"string"},{"name":"voice_type","type":"string"}]}' ;;
    esac ;;
  'generate cost') echo '{"credits":0.3}' ;;
  'generate create') echo '["job-1"]' ;;
  'generate wait') echo '{"status":"running"}' ;;
  *) exit 91 ;;
esac
"#,
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
    let config = temp.path().join("home/config.toml");
    let connected = "[skills]\nauto_sync_hours = 0\n[higgsfield]\nconnected = true\n";
    std::fs::write(&config, connected).unwrap();
    let calls = || std::fs::read_to_string(temp.path().join("calls")).unwrap_or_default();
    let created = || calls().matches("generate create").count();
    let voice = "higgsfield:Grady";
    let read = json!({ "text": "Hello there", "voice": voice });

    // Typed words name the command or the tool, with what was asked for in it.
    let song = "make a song about my cat";
    refused(
        &veecut(&root, false, &["do", song]),
        "veecut generate song --prompt 'song about my cat' --add",
    );
    let result = mcp(&root, "do", &json!({ "request": song }));
    assert!(answer(&result).contains("generate_quote"), "{result}");
    assert_eq!(calls(), "");

    // An agent gets the price. It hears that only the person can pay, or how to after a yes.
    let say = |arguments: &Value| mcp(&root, "say", arguments);
    let mut agreed = read.clone();
    agreed["credits"] = 0.3.into();
    let result = say(&read);
    for part in ["Grady reads this for 0.3", "agents may not spend"] {
        assert!(answer(&result).contains(part), "{result}");
    }
    let why = "agents_may_spend = true under [higgsfield]";
    assert!(answer(&say(&agreed)).contains(why));
    let edit = json!({ "script": "Hello there", "voice": voice, "credits": 0.3 });
    assert!(answer(&mcp(&root, "edit", &edit)).contains(why));
    let paid = ["say", "Hello there", "--voice", voice, "--yes"];
    refused(&veecut(&root, true, &paid), "Agents may not spend");
    assert_eq!(created(), 0);

    // A person sees it as well, and says yes.
    let cost = veecut(
        &root,
        false,
        &["say", "Hello there", "--voice", voice, "--cost"],
    );
    assert!(String::from_utf8_lossy(&cost.stdout).starts_with("0.3 Higgsfield credits"));
    refused(
        &veecut(&root, false, &paid[..4]),
        "--yes to accept 0.3 credits",
    );
    let script = ["edit", "--script", "Hello there", "--voice", voice];
    refused(
        &veecut(&root, false, &script),
        "--yes to accept 0.3 credits",
    );
    refused(
        &veecut(
            &root,
            false,
            &["do", "read \"Hello there\" in Grady's voice"],
        ),
        "veecut say 'Hello there' --voice higgsfield:grady",
    );
    let by_name = ["do", "voice_over", "text=Hello there", "voice=Grady"];
    refused(&veecut(&root, false, &by_name), "a request never does that");
    assert_eq!(created(), 0);
    refused(&veecut(&root, false, &paid), "still reading this");
    refused(&veecut(&root, false, &paid), "still reading this");
    assert_eq!(created(), 1, "the same words are paid once");

    std::fs::write(&config, format!("{connected}agents_may_spend = true\n")).unwrap();
    let other = json!({ "text": "Good night", "voice": voice });
    assert!(answer(&say(&other)).contains("credits=0.3"));
    assert_eq!(created(), 1);

    // A song is as long as the edit it is for, and nobody sings.
    let quote = mcp(
        &root,
        "generate_quote",
        &json!({ "media": "song", "prompt": "rain" }),
    );
    let params = &quote["structuredContent"]["params"];
    assert_eq!(params["duration"], "3", "{quote}");
    assert_eq!(params["force_instrumental"], "true", "{quote}");
}

#[test]
fn check_frames_are_png_and_agents_name_files_inside_the_workspace() {
    let (temp, root) = setup();
    titles(&root);
    let path = |name: &str| temp.path().join(name).to_str().unwrap().to_string();
    let (notes, picture, video) = (path("notes.txt"), path("frame.png"), path("cut.mp4"));
    std::fs::write(&notes, "mine").unwrap();
    let (photo, words) = (path("photo.png"), path("words.srt"));
    std::fs::write(&photo, "a picture").unwrap();
    std::fs::write(&words, "1\n00:00:00,000 --> 00:00:01,000\nmine\n").unwrap();
    let asset = format!(
        r#"{{"op":"set","path":"/assets","value":[{{"id":"asset-1","path":{photo:?},"kind":"image","role":"broll"}}]}}"#
    );
    let named = format!("file={photo}");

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
        &["edit", "--kind", "vlog", &photo],
        &["add", &photo],
        &["captions", "--import", &words],
        &["ops", &asset],
        &["do", "corner_picture", &named],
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
fn a_command_of_a_run_that_names_no_project_works_on_the_one_of_the_run() {
    let (_temp, root) = setup();
    titles(&root);
    let titles = root.join("projects/titles");
    let other = root.join("projects/other");
    std::fs::create_dir(&other).unwrap();
    std::fs::copy(titles.join(PROJECT_FILE), other.join(PROJECT_FILE)).unwrap();
    let texts = |dir: &Path| Project::load(&dir.join(PROJECT_FILE)).unwrap().tracks.len();
    let track = json!({"op": "add_track", "kind": "text"});
    // The other one was changed last.
    let touch = veecut(&root, false, &["ops", "-p", "other", &track.to_string()]);
    assert!(touch.status.success());
    let before = (texts(&titles), texts(&other));

    let of_the_run = || {
        let mut command = command(&root);
        command
            .env(AGENT_RUN_ENV, "1")
            .env(AGENT_PROJECT_ENV, &titles);
        command
    };
    let shell = of_the_run()
        .args(["ops", &track.to_string()])
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&shell.stdout);
    assert!(
        said.contains("This was titles, the project this request"),
        "{said}"
    );
    let tool = call(of_the_run(), "ops", &json!({"ops": [track]}));
    assert!(answer(&tool).contains("This was titles"), "{tool}");
    assert_eq!((texts(&titles), texts(&other)), (before.0 + 2, before.1));
    // One that is named still goes first, and an agent of somebody else's has no such project.
    let named = call(
        of_the_run(),
        "ops",
        &json!({"ops": [track], "project": "other"}),
    );
    assert!(!answer(&named).contains("This was"), "{named}");
    let mut elsewhere = command(&root);
    elsewhere.env(AGENT_PROJECT_ENV, &titles);
    let status = call(elsewhere, "status", &json!({}));
    assert_eq!(status["structuredContent"]["project"], "projects/other");
    let projects = &status["structuredContent"]["projects"];
    assert_eq!(projects[1]["project"], "titles", "{projects}");
}

#[test]
fn a_server_that_was_started_elsewhere_works_in_its_workspace_or_says_what_is_missing() {
    let (temp, root) = setup();
    titles(&root);
    let elsewhere = temp.path().join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    let mut server = command(&root);
    server.current_dir(&elsewhere);
    let frame = call(server, "frame", &json!({"at": 0.2, "out": "mine.png"}));
    assert_eq!(frame["isError"], false, "{frame}");
    assert!(root.join("mine.png").is_file());

    let mut lost = Command::new(env!("CARGO_BIN_EXE_veecut"));
    lost.current_dir(&elsewhere)
        .env("VEECUT_HOME", root.with_file_name("home"))
        .env_remove(AGENT_RUN_ENV);
    let status = call(lost, "status", &json!({}));
    let said = answer(&status);
    assert!(
        said.contains("\"--workspace\"") && !said.contains("init"),
        "{said}"
    );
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

#[test]
fn the_child_that_cleans_voices_writes_nothing_else() {
    let (temp, root) = setup();
    let mine = temp.path().join("thesis.docx");
    std::fs::write(&mine, "mine").unwrap();
    let cache = root.join("projects/talk/.cache");
    std::fs::create_dir_all(&cache).unwrap();
    let cleaned = cache.join("clean-00000000000000ff-0-1.pcm");
    let sample = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../veecut-engine/assets/sample/voice.m4a"
    );
    let clean = |agent: bool, path: &Path| {
        let job = json!([{ "source": sample, "from": 0, "to": 1, "path": path }]);
        let mut child = Command::new(env!("CARGO_BIN_EXE_veecut"));
        child.args(["__clean-voice", &job.to_string()]);
        child.env_remove(AGENT_RUN_ENV);
        if agent {
            child.env(AGENT_RUN_ENV, "1");
        }
        child.output().unwrap()
    };
    refused(&clean(false, &mine), "thesis.docx");
    refused(&clean(true, &mine), "agents");
    assert_eq!(std::fs::read_to_string(&mine).unwrap(), "mine");
    refused(&clean(true, &cleaned), "agents");
    assert!(!cleaned.exists());
    if veecut_engine::media::ffmpeg().is_ok() {
        let made = clean(false, &cleaned);
        assert!(made.status.success() && cleaned.is_file(), "{made:?}");
    }
}

#[cfg(unix)]
#[test]
fn keys_do_not_become_words_of_a_video() {
    let (_temp, root) = setup();
    titles(&root);
    std::fs::write(root.join(".env"), "GROQ_API_KEY=gsk_1234\n").unwrap();
    std::fs::create_dir(root.join("inbox")).unwrap();
    std::os::unix::fs::symlink(root.join(".env"), root.join("inbox/lines.txt")).unwrap();
    let why = "is a hidden file";
    for file in [".env", "inbox/lines.txt"] {
        for args in [
            &["say", file][..],
            &["edit", "--script", file],
            &["edit", "--kind", "promo", "--copy", file],
        ] {
            for agent in [true, false] {
                let out = veecut(&root, agent, args);
                refused(&out, why);
                assert!(!String::from_utf8_lossy(&out.stderr).contains("gsk_1234"));
            }
        }
        for (tool, arguments) in [
            ("say", json!({ "text": file, "captions": true })),
            ("edit", json!({ "script": file })),
            ("edit", json!({ "kind": "promo", "copy": file })),
        ] {
            let result = mcp(&root, tool, &arguments);
            assert_eq!(result["isError"], true, "{result}");
            assert!(answer(&result).contains(why), "{result}");
        }
    }
}

#[test]
fn an_agent_uses_a_voice_that_costs_money_only_when_the_user_lets_it() {
    let (temp, root) = setup();
    titles(&root);
    std::fs::write(root.join(".env"), "ELEVENLABS_API_KEY=1234\n").unwrap();
    let say = |agent: bool| {
        let mut say = offline(command(&root));
        say.args(["say", "Hello there", "--voice", "Sarah"]);
        say.args(["--out", "outbox/hello.wav"]).stdin(Stdio::null());
        if agent {
            say.env(AGENT_RUN_ENV, "1");
        }
        say.output().unwrap()
    };
    let sends = "asking ElevenLabs for the voice";
    // A person who names it has chosen it.
    refused(&say(false), sends);

    let why = "agents_may_pay = true under [voices]";
    let out = say(true);
    refused(&out, why);
    refused(&out, "Harper, which is free");
    for (tool, arguments) in [
        ("say", json!({ "text": "Hello there", "voice": "Sarah" })),
        ("edit", json!({ "script": "Hello there", "voice": "Sarah" })),
    ] {
        let result = call(offline(command(&root)), tool, &arguments);
        assert_eq!(result["isError"], true, "{result}");
        assert!(answer(&result).contains(why), "{result}");
    }
    // Saved for every script, it still is the person's to pay.
    let config = temp.path().join("home/config.toml");
    std::fs::write(&config, "[speak]\nvoice = \"Sarah\"\n").unwrap();
    let result = call(
        offline(command(&root)),
        "say",
        &json!({ "text": "Hello there" }),
    );
    assert!(answer(&result).contains(why), "{result}");

    std::fs::write(&config, "[voices]\nagents_may_pay = true\n").unwrap();
    refused(&say(true), sends);
}

#[test]
fn only_a_person_or_an_agent_that_can_ask_one_starts_a_download() {
    let (_temp, root) = setup();
    titles(&root);
    let words = json!({ "text": "Hello there", "voice": "Harper", "download": true });
    let why = "Nothing was downloaded, and you cannot agree to it";
    let mut say = offline(command(&root));
    say.args(["say", "Hello there", "--voice", "Harper", "--download"]);
    let out = say.env(AGENT_RUN_ENV, "1").stdin(Stdio::null()).output();
    refused(&out.unwrap(), why);
    let mut inside = offline(command(&root));
    inside.env(AGENT_RUN_ENV, "1");
    let result = call(inside, "say", &words);
    assert!(answer(&result).contains(why), "{result}");
    // This one gets as far as the network, which is not there.
    let result = call(offline(command(&root)), "say", &words);
    assert_eq!(result["isError"], true, "{result}");
    assert!(
        !answer(&result).contains("Nothing was downloaded"),
        "{result}"
    );
    assert!(answer(&result).contains("internet connection"), "{result}");
}

#[test]
fn a_sound_never_replaces_a_recording_or_a_song() {
    let (temp, root) = setup();
    titles(&root);
    let outside = temp.path().join("calm.wav");
    let kept = ["inbox/interview.wav", "my-sounds/music/song.wav"];
    for file in kept {
        std::fs::create_dir_all(root.join(file).parent().unwrap()).unwrap();
        std::fs::write(root.join(file), "mine").unwrap();
    }
    for (file, why) in kept.into_iter().zip(["inside inbox/", "in my-sounds/"]) {
        for args in [
            &["music", "pads", "--seconds", "3", "--out", file][..],
            // Not even the voice is looked for.
            &["say", "Hello there", "--voice", "Harper", "--out", file],
            &["render", "--audio", file],
        ] {
            for agent in [true, false] {
                refused(&veecut(&root, agent, args), why);
            }
        }
        assert_eq!(std::fs::read_to_string(root.join(file)).unwrap(), "mine");
    }
    let outside = outside.to_str().unwrap();
    let calm = ["music", "pads", "--seconds", "3", "--out", outside];
    refused(&veecut(&root, true, &calm), "outside this workspace");
    let hello = ["say", "Hello there", "--voice", "Harper", "--out", outside];
    refused(&veecut(&root, true, &hello), "outside this workspace");
    let made = veecut(&root, false, &calm);
    assert!(made.status.success(), "{made:?}");
    assert!(Path::new(outside).is_file());
}

/// There is no project, so that this opens no microphone whatever happens.
#[cfg(feature = "studio")]
#[test]
fn nobody_records_without_a_terminal() {
    let (_temp, root) = setup();
    let record = ["record", "--seconds", "1"];
    refused(&veecut(&root, false, &record), "only in a terminal");
    refused(&veecut(&root, true, &record), "inside an agent run");
}

#[cfg(unix)]
#[test]
fn the_command_for_a_recording_runs_nothing_in_its_name() {
    let (temp, root) = setup();
    std::fs::create_dir(root.join("inbox")).unwrap();
    let name = "take $(touch ran) `touch ran` it's.mp4";
    std::fs::write(root.join("inbox").join(name), "x").unwrap();
    let status = veecut(&root, false, &["--json", "status"]);
    let status: Value = serde_json::from_slice(&status.stdout).unwrap();
    let next = status["next"].as_str().unwrap();
    let pasted = Command::new("sh")
        .args([
            "-c",
            &format!("veecut() {{ printf '%s|' \"$@\"; }}; {next}"),
        ])
        .current_dir(temp.path())
        .output()
        .unwrap();
    let words = String::from_utf8_lossy(&pasted.stdout);
    assert_eq!(words, format!("edit|inbox/{name}|"), "{next}");
    assert!(!temp.path().join("ran").exists());
}
