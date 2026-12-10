use super::*;

#[test]
fn environment_filter_keeps_runtime_and_higgsfield_settings() {
    for key in ["GROQ_API_KEY", "GITHUB_TOKEN", "APP_SECRET", "DB_PASSWORD", "mixed_Token"] {
        assert!(private_env(OsStr::new(key)), "{key}");
    }
    for key in ["HIGGSFIELD_TOKEN", "HIGGSFIELD_API_KEY", "HOME", "APPDATA", "HTTPS_PROXY", "LANG", "PATH"] {
        assert!(!private_env(OsStr::new(key)), "{key}");
    }
}

#[test]
fn errors_never_echo_account_json_or_email() {
    let message = safe_error("{\"email\":\"owner@example.test\"}\nError: failed for owner@example.test\nsecret detail\nHint: Run: hf auth login");
    assert!(message.contains("Hint: Run: hf auth login"));
    assert!(!message.contains("owner@"));
    assert!(!message.contains("secret detail"));
    assert!(!safe_error("Error: bearer abc.secret.token\n").contains("abc.secret"));
}

#[test]
fn limits_refuse_excess_daily_spend_changed_price_and_invalid_values() {
    let limits = Limits { per_job: 40.0, per_day: 200.0 };
    assert!(check_limits(0.75, 0.75, 0.0, &limits).is_ok());
    assert!(check_limits(40.01, 40.01, 0.0, &limits).unwrap_err().to_string().contains("max_credits_per_job"));
    assert!(check_limits(15.0, 15.0, 190.0, &limits).unwrap_err().to_string().contains("max_credits_per_day"));
    assert!(check_limits(15.0, 14.0, 0.0, &limits).unwrap_err().to_string().contains("price changed to 15"));
    assert!(check_limits(15.0, f64::NAN, 0.0, &limits).is_err());
    assert!(check_limits(15.0, 15.0, 0.0, &Limits { per_job: f64::INFINITY, per_day: 200.0 }).is_err());
}

#[test]
fn global_spend_is_rolling_and_corruption_fails_closed() {
    let tmp = tempfile::tempdir().unwrap();
    assert_eq!(spent_today(tmp.path()), 0.0);
    let row = |hours, credits, workspace: &str| Spend {
        created_at: (Utc::now() - chrono::Duration::hours(hours)).to_rfc3339(),
        job_id: format!("job-{hours}"), model: IMAGE_MODEL.into(), credits,
        workspace: PathBuf::from(workspace),
    };
    let rows = [row(25, 100.0, "/workspace-a"), row(1, 0.75, "/workspace-b"), row(2, 15.0, "/workspace-a")];
    let text = rows.iter().map(|r| serde_json::to_string(r).unwrap()).collect::<Vec<_>>().join("\n");
    fs::write(tmp.path().join(LEDGER), text).unwrap();
    assert_eq!(spent_today(tmp.path()), 15.75);
    fs::write(tmp.path().join(LEDGER), "{broken").unwrap();
    assert!(spent_today(tmp.path()).is_infinite());
}

#[test]
fn result_download_requires_https_before_touching_files() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = Workspace { root: tmp.path().into() };
    for url in ["http://127.0.0.1/result", "file:///etc/passwd", "ftp://example.test/file", "//example.test/file"] {
        let error = footage::fetch_generated(&ws, "job-1", url, MediaKind::Image, &Source::default()).unwrap_err();
        assert!(error.to_string().contains("https://"));
    }
    assert!(!ws.footage().exists());
}

#[test]
fn confined_start_image_rejects_documents_and_outside_files() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = Workspace { root: tmp.path().join("workspace") };
    fs::create_dir_all(&ws.root).unwrap();
    fs::write(ws.root.join("note.txt"), "not an image").unwrap();
    fs::write(ws.root.join("picture.png"), b"\x89PNG\r\n\x1a\n").unwrap();
    fs::write(tmp.path().join("outside.png"), b"\x89PNG\r\n\x1a\n").unwrap();
    assert!(confined_image(&ws, Path::new("picture.png")).is_ok());
    assert!(confined_image(&ws, Path::new("note.txt")).is_err());
    assert!(confined_image(&ws, Path::new("../outside.png")).is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(tmp.path().join("outside.png"), ws.root.join("escape.png")).unwrap();
        assert!(confined_image(&ws, Path::new("escape.png")).is_err());
    }
}

#[test]
fn model_parameters_cannot_inject_commands_or_uploads() {
    let schema = vec![
        Param { name: "image_references".into(), kind: "array".into(), default: Value::Null, required: false, choices: vec![] },
        Param { name: "items".into(), kind: "array".into(), default: Value::Null, required: false, choices: vec![] },
        Param { name: "quality".into(), kind: "string".into(), default: Value::Null, required: false, choices: vec![] },
    ];
    for (name, value) in [("image_references", "/etc/passwd"), ("items", "@/etc/passwd"), ("quality", "@/etc/passwd"), ("--json", "false")] {
        let job = Job { model: IMAGE_MODEL.into(), prompt: "test".into(), params: [(name.into(), value.into())].into(), ..Job::default() };
        assert!(job_args("cost", &job, &schema).is_err(), "{name}");
    }
    let prompt = "harbour; touch /tmp/never `id` $(id) \"quote\"";
    let job = Job { model: IMAGE_MODEL.into(), prompt: prompt.into(), ..Job::default() };
    let argv = job_args("cost", &job, &schema).unwrap();
    assert_eq!(argv[4], prompt);
    assert_eq!(argv.len(), 6);
}

#[test]
fn resolves_npm_launcher_to_vendor_and_refuses_bare_cmd() {
    let tmp = tempfile::tempdir().unwrap();
    let cli = tmp.path().join("node_modules/@higgsfield/cli");
    fs::create_dir_all(cli.join("bin")).unwrap();
    fs::create_dir_all(cli.join("vendor")).unwrap();
    let launcher = cli.join("bin/higgsfield.js");
    fs::write(&launcher, "must not run javascript").unwrap();
    let binary = cli.join("vendor").join(if cfg!(windows) { "hf.exe" } else { "hf" });
    fs::write(&binary, "native").unwrap();
    let hf = Higgsfield::resolve(&launcher).unwrap();
    assert_eq!(hf.program, fs::canonicalize(binary).unwrap());
    assert!(hf.npm);
    assert!(!hf.blocked_shim);
    let shim = tmp.path().join("higgsfield.cmd");
    fs::write(&shim, "must not run cmd.exe").unwrap();
    assert!(Higgsfield::resolve(&shim).unwrap().blocked_shim);
    fs::write(cli.join("vendor/hf.exe"), "native").unwrap();
    assert!(!Higgsfield::resolve(&shim).unwrap().blocked_shim);
    #[cfg(unix)]
    {
        let alias = tmp.path().join("higgsfield");
        std::os::unix::fs::symlink(&launcher, &alias).unwrap();
        assert!(Higgsfield::resolve(&alias).unwrap().npm);
    }
}

#[cfg(unix)]
const FAKE: &str = r##"#!/bin/sh
case "$1 $2" in
  'account status')
    case "$HIGGSFIELD_TEST_CASE" in
      signedout) echo 'Error: Not authenticated.' >&2; exit 2;;
      no-workspace) echo 'Error: No workspace selected.' >&2; exit 4;;
      failure) echo 'Error: Failed for owner@example.test' >&2; echo 'Hint: Check again' >&2; exit 1;;
    esac
    test -z "$TEST_API_KEY$TEST_TOKEN$TEST_SECRET$TEST_PASSWORD" || exit 1
    test "$HIGGSFIELD_TEST_TOKEN" = allowed || exit 1
    printf '%s\n' '{"credits":4061.35,"subscription_plan_type":"ultra","email":"owner@example.test"}' ;;
  'model list') printf '%s\n' '[{"job_set_type":"gpt_image_2_6","name":"GPT Image 2.6"},{"job_set_type":"seedance_2_5","name":"Seedance 2.5"}]' ;;
  'model get')
    if test "$3" = seedance_2_5; then
      printf '%s\n' '{"display_name":"Seedance 2.5","type":"video","params":[{"name":"prompt","type":"string","required":true},{"name":"draft","type":"boolean"},{"name":"duration","type":"integer"},{"name":"resolution","type":"string"},{"name":"mode","type":"string"},{"name":"start_image","type":"object|null"},{"name":"aspect_ratio","type":"string","enum":["9:16","16:9","3:4","1:1"]}]}'
    else
      printf '%s\n' '{"display_name":"GPT Image 2.6","type":"image","params":[{"name":"prompt","type":"string","required":true},{"name":"aspect_ratio","type":"string","enum":["9:16","16:9","3:4","1:1"]}]}'
    fi ;;
  'generate cost') printf '%s\n' '{"credits":0.75}' ;;
  'generate create') printf '%s\n' created >> "$HIGGSFIELD_TEST_WS/created"; printf '%s\n' '["fake-job-1"]' ;;
  'generate wait')
    test -s "$HIGGSFIELD_TEST_WS/.veecut/higgsfield-jobs.json" || exit 1
    printf '%s\n' waited >> "$HIGGSFIELD_TEST_WS/waited"
    if test -f "$HIGGSFIELD_TEST_WS/resume"; then
      printf '%s\n' '{"id":"fake-job-1","status":"running"}'
    else
      exec sleep 5
    fi ;;
  'generate get') printf '%s\n' '{"id":"fake-job-1","status":"running"}' ;;
  *) echo 'Error: unexpected fake command' >&2; exit 1;;
esac
"##;

#[cfg(unix)]
fn subprocess(case: &str) {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let executable = tmp.path().join("fake-higgsfield");
    fs::write(&executable, FAKE).unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    let ws = tmp.path().join("workspace");
    fs::create_dir(&ws).unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "generate::tests::fake_cli_process", "--nocapture"])
        .env("VEECUT_HIGGSFIELD", &executable)
        .env("VEECUT_HOME", tmp.path().join("home"))
        .env("HIGGSFIELD_TEST_WS", &ws)
        .env("HIGGSFIELD_TEST_CASE", case)
        .env("HIGGSFIELD_TEST_TOKEN", "allowed")
        .env("TEST_API_KEY", "removed").env("TEST_TOKEN", "removed")
        .env("TEST_SECRET", "removed").env("TEST_PASSWORD", "removed")
        .output().unwrap();
    assert!(output.status.success(), "{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
}

#[cfg(unix)]
#[test]
fn fake_cli_readiness_mapping_and_filtered_environment() {
    for case in ["ready", "signedout", "no-workspace", "failure", "missing"] { subprocess(case); }
}

#[cfg(unix)]
#[test]
fn fake_cli_fractional_quotes_and_default_aspect() { subprocess("quote"); }

#[cfg(unix)]
#[test]
fn fake_cli_refuses_each_limit_and_price_change_before_create() { subprocess("limits"); }

#[cfg(unix)]
#[test]
fn fake_cli_records_before_wait_and_resumes_after_timeout() { subprocess("resume"); }

#[cfg(unix)]
#[test]
fn fake_cli_process() {
    let Ok(case) = std::env::var("HIGGSFIELD_TEST_CASE") else { return; };
    let hf = Higgsfield::find().expect("fake binary resolved through VEECUT_HIGGSFIELD");
    let ws = Workspace { root: std::env::var_os("HIGGSFIELD_TEST_WS").unwrap().into() };
    let job = Job { model: IMAGE_MODEL.into(), prompt: "a harbour".into(), ..Job::default() };
    match case.as_str() {
        "ready" => {
            assert_eq!(hf.status(), Readiness::Ready { plan: "ultra".into(), credits: 4061.35 });
            assert!(!serde_json::to_string(&hf.status()).unwrap().contains("owner"));
        },
        "signedout" => assert_eq!(hf.status(), Readiness::SignedOut),
        "no-workspace" => assert_eq!(hf.status(), Readiness::NoWorkspace),
        "failure" => {
            let Readiness::CheckFailed(message) = hf.status() else { panic!("expected check failure") };
            assert!(!message.contains("owner@"));
        },
        "missing" => {
            let missing = Higgsfield { program: ws.root.join("missing"), npm: false, blocked_shim: false };
            assert_eq!(missing.status(), Readiness::NotInstalled);
            assert!(Higgsfield::resolve(&missing.program).is_none());
        },
        "quote" => {
            assert_eq!(hf.quote(&job).unwrap(), 0.75);
            let canvas = Canvas { width: 1080, height: 1350, fps: 30.0 };
            let prepared = prepare_job(&hf, Media::Video, None, "harbour", None, BTreeMap::new(), Some(&canvas)).unwrap();
            assert_eq!(prepared.params["aspect_ratio"], "3:4");
            assert_eq!(prepared.params["draft"], "true");
            assert_eq!(prepared.params["duration"], "5");
        },
        "limits" => {
            for (accepted, limits, expected) in [
                (0.75, Limits { per_job: 0.5, per_day: 200.0 }, "max_credits_per_job"),
                (0.75, Limits { per_job: 40.0, per_day: 0.5 }, "max_credits_per_day"),
                (0.5, Limits { per_job: 40.0, per_day: 200.0 }, "price changed"),
            ] {
                let error = generate(&ws, &hf, &job, accepted, &limits, Duration::ZERO, &Stop::default(), &mut |_| {}).unwrap_err();
                assert!(error.to_string().contains(expected), "{error:#}");
                assert!(!ws.root.join("created").exists());
            }
        },
        "resume" => {
            let result = generate(&ws, &hf, &job, 0.75, &Limits { per_job: 40.0, per_day: 200.0 },
                Duration::from_millis(100), &Stop::default(), &mut |_| {}).unwrap();
            assert_eq!(result, Outcome::Running { job_id: "fake-job-1".into() });
            assert_eq!(jobs(&ws).unwrap()[0].status, "pending");
            assert_eq!(spent_today(&config::home()), 0.75);
            assert_eq!(fs::read_to_string(ws.root.join("waited")).unwrap().lines().count(), 1);
            fs::write(ws.root.join("resume"), "resume now").unwrap();
            assert_eq!(resume(&ws, &hf, "fake-job-1", Duration::from_secs(1), &Stop::default(), &mut |_| {}).unwrap(), result);
            assert_eq!(fs::read_to_string(ws.root.join("created")).unwrap().lines().count(), 1);
            assert_eq!(fs::read_to_string(ws.root.join("waited")).unwrap().lines().count(), 2);
            let stopped = Stop::default();
            stopped.stop();
            assert_eq!(resume(&ws, &hf, "fake-job-1", Duration::from_secs(1), &stopped, &mut |_| {}).unwrap(), result);
        },
        _ => panic!("unknown fake scenario"),
    }
}
