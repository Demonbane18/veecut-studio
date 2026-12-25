use super::*;

#[test]
fn environment_filter_keeps_runtime_and_higgsfield_settings() {
    for key in [
        "GROQ_API_KEY",
        "GITHUB_TOKEN",
        "APP_SECRET",
        "DB_PASSWORD",
        "mixed_Token",
    ] {
        assert!(private_env(OsStr::new(key)), "{key}");
    }
    for key in [
        "HIGGSFIELD_TOKEN",
        "HIGGSFIELD_API_KEY",
        "HOME",
        "APPDATA",
        "HTTPS_PROXY",
        "LANG",
        "PATH",
    ] {
        assert!(!private_env(OsStr::new(key)), "{key}");
    }
}

#[test]
fn errors_never_echo_account_json_or_email() {
    let message = safe_error(
        "{\"email\":\"owner@example.test\"}\nError: failed for owner@example.test\nsecret detail\nHint: Run: hf auth login",
    );
    assert!(message.contains("Hint: Run: hf auth login"));
    assert!(!message.contains("owner@"));
    assert!(!message.contains("secret detail"));
    assert!(!safe_error("Error: bearer abc.secret.token\n").contains("abc.secret"));
}

#[test]
fn an_unreachable_service_is_named_as_a_connection_problem() {
    assert_eq!(
        safe_error("Error: request failed (no response received)\n"),
        "Could not reach Higgsfield: request failed (no response received). Check your internet connection, then check again. If other websites open, try another network."
    );
    assert_eq!(
        safe_error("Error: Not authenticated.\n"),
        "Error: Not authenticated."
    );
}

#[test]
fn limits_refuse_excess_daily_spend_changed_price_and_invalid_values() {
    let limits = Limits {
        per_job: 40.0,
        per_day: 200.0,
    };
    assert!(check_limits(0.75, 0.75, 0.0, &limits).is_ok());
    assert!(
        check_limits(40.01, 40.01, 0.0, &limits)
            .unwrap_err()
            .to_string()
            .contains("max_credits_per_job")
    );
    assert!(
        check_limits(15.0, 15.0, 190.0, &limits)
            .unwrap_err()
            .to_string()
            .contains("max_credits_per_day")
    );
    assert!(
        check_limits(15.0, 14.0, 0.0, &limits)
            .unwrap_err()
            .to_string()
            .contains("price changed to 15")
    );
    assert!(check_limits(15.0, f64::NAN, 0.0, &limits).is_err());
    assert!(
        check_limits(
            15.0,
            15.0,
            0.0,
            &Limits {
                per_job: f64::INFINITY,
                per_day: 200.0
            }
        )
        .is_err()
    );
}

#[test]
fn global_spend_is_rolling_and_corruption_fails_closed() {
    let tmp = tempfile::tempdir().unwrap();
    assert_eq!(spent_today(tmp.path()), 0.0);
    let row = |hours, credits, workspace: &str| Spend {
        created_at: (Utc::now() - chrono::Duration::hours(hours)).to_rfc3339(),
        job_id: format!("job-{hours}"),
        model: IMAGE_MODEL.into(),
        credits,
        workspace: PathBuf::from(workspace),
    };
    let rows = [
        row(25, 100.0, "/workspace-a"),
        row(1, 0.75, "/workspace-b"),
        row(2, 15.0, "/workspace-a"),
    ];
    let text = rows
        .iter()
        .map(|r| serde_json::to_string(r).unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(tmp.path().join(LEDGER), text).unwrap();
    assert_eq!(spent_today(tmp.path()), 15.75);
    fs::write(tmp.path().join(LEDGER), "{broken").unwrap();
    assert!(spent_today(tmp.path()).is_infinite());
}

#[test]
fn result_download_requires_https_before_touching_files() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = Workspace {
        root: tmp.path().into(),
    };
    for url in [
        "http://127.0.0.1/result",
        "file:///etc/passwd",
        "ftp://example.test/file",
        "//example.test/file",
    ] {
        let error = footage::fetch_generated(
            &ws,
            "job-1",
            url,
            MediaKind::Image,
            &Source::default(),
            &Stop::default(),
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap_err();
        assert!(error.to_string().contains("https://"));
    }
    assert!(!ws.footage().exists());
}

#[test]
fn cancelled_download_and_contended_lock_stay_resumable() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = Workspace {
        root: tmp.path().into(),
    };
    let stop = Stop::default();
    stop.stop();
    let result = footage::fetch_generated(
        &ws,
        "stopped",
        "https://example.invalid/result",
        MediaKind::Image,
        &Source::default(),
        &stop,
        Instant::now() + Duration::from_secs(1),
    );
    assert!(result.unwrap_err().to_string().contains("paused"));
    let lock = ws.root.join("download.lock");
    let _held = fsutil::lock(&lock).unwrap().unwrap();
    let started = Instant::now();
    assert!(
        lock_until(
            &lock,
            Instant::now() + Duration::from_millis(50),
            &Stop::default()
        )
        .unwrap()
        .is_none()
    );
    assert!(started.elapsed() < Duration::from_secs(1));
    assert!(
        lock_until(&lock, Instant::now() + Duration::from_secs(10), &stop)
            .unwrap()
            .is_none()
    );
}

#[test]
fn confined_start_image_rejects_documents_and_outside_files() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = Workspace {
        root: tmp.path().join("workspace"),
    };
    fs::create_dir_all(&ws.root).unwrap();
    fs::write(ws.root.join("note.txt"), "not an image").unwrap();
    fs::write(ws.root.join("picture.png"), b"\x89PNG\r\n\x1a\n").unwrap();
    fs::write(tmp.path().join("outside.png"), b"\x89PNG\r\n\x1a\n").unwrap();
    assert!(confined_image(&ws, Path::new("picture.png")).is_ok());
    assert!(confined_image(&ws, Path::new("note.txt")).is_err());
    assert!(confined_image(&ws, Path::new("../outside.png")).is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(tmp.path().join("outside.png"), ws.root.join("escape.png"))
            .unwrap();
        assert!(confined_image(&ws, Path::new("escape.png")).is_err());
    }
}

#[test]
fn model_parameters_cannot_inject_commands_or_uploads() {
    let schema = vec![
        Param {
            name: "image_references".into(),
            kind: "array".into(),
            default: Value::Null,
            required: false,
            choices: vec![],
        },
        Param {
            name: "items".into(),
            kind: "array".into(),
            default: Value::Null,
            required: false,
            choices: vec![],
        },
        Param {
            name: "quality".into(),
            kind: "string".into(),
            default: Value::Null,
            required: false,
            choices: vec![],
        },
    ];
    for (name, value) in [
        ("image_references", "/etc/passwd"),
        ("items", "@/etc/passwd"),
        ("quality", "@/etc/passwd"),
        ("--json", "false"),
    ] {
        let job = Job {
            model: IMAGE_MODEL.into(),
            prompt: "test".into(),
            params: [(name.into(), value.into())].into(),
            ..Job::default()
        };
        assert!(job_args("cost", &job, &schema).is_err(), "{name}");
    }
    for kind in ["file", "media", "json", "array|string", "object|null"] {
        let schema = [Param {
            name: "quality".into(),
            kind: kind.into(),
            default: Value::Null,
            required: false,
            choices: vec![],
        }];
        let job = Job {
            model: IMAGE_MODEL.into(),
            prompt: "test".into(),
            params: [("quality".into(), "/etc/passwd".into())].into(),
            ..Job::default()
        };
        assert!(job_args("cost", &job, &schema).is_err(), "{kind}");
    }
    let schema = [Param {
        name: "generate_audio".into(),
        kind: "boolean".into(),
        default: Value::Bool(true),
        required: false,
        choices: vec![],
    }];
    let job = Job {
        model: VIDEO_MODEL.into(),
        prompt: "test".into(),
        params: [("generate_audio".into(), "false".into())].into(),
        ..Job::default()
    };
    assert!(job_args("cost", &job, &schema).is_ok());
    let prompt = "harbour; touch /tmp/never `id` $(id) \"quote\"";
    let job = Job {
        model: IMAGE_MODEL.into(),
        prompt: prompt.into(),
        ..Job::default()
    };
    let argv = job_args("cost", &job, &schema).unwrap();
    assert_eq!(argv[4], prompt);
    assert_eq!(argv.len(), 6);
}

#[test]
fn generated_sources_import_once_and_do_not_need_rights_approval() {
    use crate::project::VideoKind;
    let tmp = tempfile::tempdir().unwrap();
    let ws = Workspace {
        root: tmp.path().into(),
    };
    let dir = ws.root.join("projects/generated");
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(ws.footage()).unwrap();
    let path = ws.footage().join("higgsfield-test.png");
    image::RgbaImage::from_pixel(32, 32, image::Rgba([10, 20, 30, 255]))
        .save(&path)
        .unwrap();
    let source = Source {
        provider: "higgsfield".into(),
        title: "GPT Image 2.6 (AI-generated)".into(),
        license: LICENSE.into(),
        credit: Some("AI-generated with Higgsfield. Job test. Prompt: synthetic".into()),
        ..Source::default()
    };
    fs::write(
        path.with_file_name("higgsfield-test.png.source.json"),
        serde_json::to_vec(&source).unwrap(),
    )
    .unwrap();
    let generated = Generated {
        path,
        job_id: "test".into(),
        credits: 0.75,
        media: Media::Image,
    };
    let mut project = Project::new("generated", VideoKind::Explainer, Canvas::vertical());
    let id = import(&ws, &mut project, &dir, &generated, Some(0.0)).unwrap();
    assert_eq!(
        import(&ws, &mut project, &dir, &generated, None).unwrap(),
        id
    );
    assert_eq!(project.assets.len(), 1);
    assert_eq!(project.sources[&id], source);
    assert!(!project.sources[&id].flag);
    assert!(!project.sources[&id].approved);
    footage::check_final(&project).unwrap();
}

/// A second of sound with where it came from, as a finished job leaves it.
fn made(ws: &Workspace, id: &str, media: Media, title: &str) -> Generated {
    fs::create_dir_all(ws.footage()).unwrap();
    let path = ws.footage().join(format!("higgsfield-{id}.wav"));
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 8_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut wav = hound::WavWriter::create(&path, spec).unwrap();
    for i in 0..24_000 {
        wav.write_sample(((i as f32 * 0.2).sin() * 9_000.0) as i16)
            .unwrap();
    }
    wav.finalize().unwrap();
    let source = Source {
        provider: "higgsfield".into(),
        title: title.into(),
        ..Source::default()
    };
    let beside = footage::sidecar_path(&path);
    fs::write(beside, serde_json::to_vec(&source).unwrap()).unwrap();
    Generated {
        path,
        job_id: id.into(),
        credits: 1.0,
        media,
    }
}

#[test]
fn a_song_plays_under_the_whole_edit_and_a_sound_where_it_was_asked_for() {
    use crate::project::{Item, TrackKind, VideoKind};
    let tmp = tempfile::tempdir().unwrap();
    let ws = Workspace {
        root: tmp.path().into(),
    };
    let dir = ws.root.join("projects/heard");
    fs::create_dir_all(&dir).unwrap();
    let mut project = Project::new("heard", VideoKind::Vlog, Canvas::vertical());
    assert_eq!(song_seconds(&project), 30.0);
    let title = serde_json::json!({"op": "add_text", "text": "Hi", "start": 0.0, "duration": 7.2});
    ops::apply(&mut project, &serde_json::from_value(title).unwrap()).unwrap();
    assert_eq!(song_seconds(&project), 8.0);

    let song = made(&ws, "song", Media::Song, "A calm song (AI-generated)");
    // Without a time it only is a file of the project.
    import(&ws, &mut project, &dir, &song, None).unwrap();
    let heard = |project: &Project| -> Vec<(AssetRole, f64, f64)> {
        let tracks = project.tracks.iter();
        let items = tracks
            .filter(|track| track.kind == TrackKind::Audio)
            .flat_map(|track| &track.items);
        let role = |item: &Item| project.asset(&item.clip().unwrap().asset).unwrap().role;
        items
            .map(|item| (role(item), item.start, item.end()))
            .collect()
    };
    assert!(heard(&project).is_empty());
    import(&ws, &mut project, &dir, &song, Some(4.0)).unwrap();
    let laid = heard(&project);
    assert!(laid.iter().all(|(role, ..)| *role == AssetRole::Music));
    assert_eq!(laid[0].1, 0.0);
    assert!((laid.last().unwrap().2 - 7.2).abs() < 0.1, "{laid:?}");

    let door = made(&ws, "door", Media::Sound, "a door creaks (AI-generated)");
    let id = import(&ws, &mut project, &dir, &door, Some(4.0)).unwrap();
    let sound = heard(&project)
        .into_iter()
        .find(|(role, ..)| *role == AssetRole::Sfx);
    assert_eq!(sound.unwrap().1, 4.0);
    assert_eq!(project.sources[&id].title, "a door creaks (AI-generated)");
}

#[test]
fn higgsfields_one_word_for_sound_is_told_apart_by_the_model() {
    for (kind, model, made) in [
        ("audio", "elevenlabs_music_v2_5", Some(Media::Song)),
        ("audio", "sonilo_music", Some(Media::Song)),
        ("audio", "mirelo_text_to_sfx_2", Some(Media::Sound)),
        ("audio", "text2speech_v2", Some(Media::Voice)),
        ("image", "gpt_image_2_6", Some(Media::Image)),
        ("3d", "some_mesh", None),
    ] {
        assert_eq!(Media::of(kind, model), made, "{model}");
    }
    for media in [Media::Song, Media::Sound, Media::Voice] {
        assert_eq!(Media::of("audio", media.usual_model()), Some(media));
        assert!(media.is_heard() && MediaKind::from(media).is_audio());
    }
    assert_eq!(first_words("a door"), "a door");
    let long = first_words("a happy song about my cat who sleeps all day on the keyboard");
    assert_eq!(long, "a happy song about my cat who sleeps all…");
}

#[test]
fn config_keeps_fractional_credit_limits_and_defaults() {
    let config: config::Config = toml::from_str("").unwrap();
    assert_eq!(
        config.higgsfield_limits(),
        Limits {
            per_job: 40.0,
            per_day: 200.0
        }
    );
    let config: config::Config =
        toml::from_str("[higgsfield]\nmax_credits_per_job=0.5\nmax_credits_per_day=1.75\n")
            .unwrap();
    assert_eq!(
        config.higgsfield_limits(),
        Limits {
            per_job: 0.5,
            per_day: 1.75
        }
    );
}

#[cfg(unix)]
#[test]
fn the_cli_is_found_where_agents_are_when_an_app_has_a_short_path() {
    const EXPECTED: &str = "VEECUT_TEST_HIGGSFIELD_AT";
    if let Some(expected) = std::env::var_os(EXPECTED) {
        let found = Higgsfield::find().expect("found outside PATH");
        assert_eq!(found.program, fs::canonicalize(expected).unwrap());
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let cli = home.path().join(".local/bin/higgsfield");
    fs::create_dir_all(cli.parent().unwrap()).unwrap();
    fs::write(&cli, "#!/bin/sh\n").unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "generate::tests::the_cli_is_found_where_agents_are_when_an_app_has_a_short_path",
        ])
        .env(EXPECTED, &cli)
        .env("HOME", home.path())
        // What macOS gives an app opened from Finder.
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env_remove("VEECUT_HIGGSFIELD")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("1 passed"), "{text}");
}

#[test]
fn resolves_npm_launcher_to_vendor_and_refuses_bare_cmd() {
    let tmp = tempfile::tempdir().unwrap();
    let cli = tmp.path().join("node_modules/@higgsfield/cli");
    fs::create_dir_all(cli.join("bin")).unwrap();
    fs::create_dir_all(cli.join("vendor")).unwrap();
    let launcher = cli.join("bin/higgsfield.js");
    fs::write(&launcher, "must not run javascript").unwrap();
    let binary = cli
        .join("vendor")
        .join(if cfg!(windows) { "hf.exe" } else { "hf" });
    fs::write(&binary, "native").unwrap();
    let hf = Higgsfield::resolve(&launcher).unwrap();
    assert_eq!(hf.program, fs::canonicalize(binary).unwrap());
    assert!(hf.npm);
    assert!(!hf.blocked_shim);
    // A `.cmd` with no vendored binary beside it is refused rather than run through cmd.exe.
    // It lives in its own folder: on Windows the step above already made `vendor/hf.exe`.
    let bare = tempfile::tempdir().unwrap();
    let lone = bare.path().join("higgsfield.cmd");
    fs::write(&lone, "must not run cmd.exe").unwrap();
    assert!(Higgsfield::resolve(&lone).unwrap().blocked_shim);
    let shim = tmp.path().join("higgsfield.cmd");
    fs::write(&shim, "must not run cmd.exe").unwrap();
    fs::write(cli.join("vendor/hf.exe"), "native").unwrap();
    assert!(!Higgsfield::resolve(&shim).unwrap().blocked_shim);
    let extensionless = tmp.path().join("higgsfield");
    fs::write(&extensionless, "#!/bin/sh\nexec node higgsfield.js\n").unwrap();
    assert_eq!(
        Higgsfield::resolve(&extensionless).unwrap().program,
        fs::canonicalize(cli.join("vendor/hf.exe")).unwrap()
    );
    #[cfg(unix)]
    {
        let alias = tmp.path().join("higgsfield-alias");
        std::os::unix::fs::symlink(&launcher, &alias).unwrap();
        assert!(Higgsfield::resolve(&alias).unwrap().npm);
    }
}

#[cfg(unix)]
const FAKE: &str = r##"#!/bin/sh
case "$1 $2" in
  'account status')
    echo asked >> "$HIGGSFIELD_TEST_WS/asked"
    case "$HIGGSFIELD_TEST_CASE" in
      lost)
        case $(($(wc -l < "$HIGGSFIELD_TEST_WS/asked"))) in
          1) exec sleep 5;;
          2) echo 'Error: request failed (no response received)' >&2; exit 1;;
        esac;;
      offline) echo 'Error: request failed (no response received)' >&2; exit 1;;
      signedout) echo 'Error: Not authenticated.' >&2; exit 2;;
      no-workspace) echo 'Error: No workspace selected.' >&2; exit 4;;
      failure) echo 'Error: Failed for owner@example.test' >&2; echo 'Hint: Check again' >&2; exit 1;;
    esac
    test -z "$TEST_API_KEY$TEST_TOKEN$TEST_SECRET$TEST_PASSWORD" || exit 1
    test "$HIGGSFIELD_TEST_TOKEN" = allowed || exit 1
    printf '%s\n' '{"credits":4061.35,"subscription_plan_type":"ultra","email":"owner@example.test"}' ;;
  'model list')
    if test "$3" = --audio; then
      printf '%s\n' '[{"job_type":"elevenlabs_music_v2_5","display_name":"Music"},{"job_type":"mirelo_text_to_sfx_2","display_name":"SFX"},{"job_type":"text2speech_v2","display_name":"Speech"}]'
      exit 0
    fi
    printf '%s\n' '[{"job_type":"gpt_image_2_6","display_name":"GPT Image 2.6","type":"image"},{"job_type":"seedance_2_5","display_name":"Seedance 2.5","type":"video"}]' ;;
  'model get')
    case "$3" in
      *music*)
        printf '%s\n' '{"display_name":"Music","type":"audio","params":[{"name":"prompt","type":"string","required":true},{"name":"duration","type":"number","required":true},{"name":"force_instrumental","type":"boolean","default":false},{"name":"lyrics","type":"string|null"},{"name":"batch_size","type":"integer","default":1}]}'
        exit 0 ;;
      *sfx*)
        printf '%s\n' '{"display_name":"SFX","type":"audio","params":[{"name":"prompt","type":"string","required":true},{"name":"duration","type":"number","required":true},{"name":"num_variants","type":"integer","default":1}]}'
        exit 0 ;;
    esac
    if test "$3" = seedance_2_5; then
      printf '%s\n' '{"display_name":"Seedance 2.5","type":"video","params":[{"name":"prompt","type":"string","required":true},{"name":"draft","type":"boolean"},{"name":"duration","type":"integer"},{"name":"resolution","type":"string"},{"name":"mode","type":"string"},{"name":"start_image","type":"object|null"},{"name":"aspect_ratio","type":"string","enum":["9:16","16:9","3:4","1:1"]}]}'
    else
      printf '%s\n' '{"display_name":"GPT Image 2.6","type":"image","params":[{"name":"prompt","type":"string","required":true},{"name":"aspect_ratio","type":"string","enum":["9:16","16:9","3:4","1:1"]}]}'
    fi ;;
  'generate cost') printf '%s\n' '{"credits":0.75}' ;;
  'generate create')
    printf '%s\n' created >> "$HIGGSFIELD_TEST_WS/created"
    if test "$HIGGSFIELD_TEST_CASE" = lost; then echo 'Error: request failed (no response received)' >&2; exit 1; fi
    if test "$HIGGSFIELD_TEST_CASE" = heard; then echo 'Error: Higgsfield API request failed.' >&2; exit 1; fi
    printf '%s\n' '["fake-job-1"]' ;;
  'generate wait')
    test -s "$HIGGSFIELD_TEST_WS/.veecut/higgsfield-jobs.json" || exit 1
    printf '%s\n' waited >> "$HIGGSFIELD_TEST_WS/waited"
    if test "$HIGGSFIELD_TEST_CASE" = timeout; then echo 'Error: timed out' >&2; exit 1; fi
    if test -f "$HIGGSFIELD_TEST_WS/resume"; then
      printf '%s\n' '{"id":"fake-job-1","status":"running"}'
    else
      exec sleep 5
    fi ;;
  'generate get')
    if test "$HIGGSFIELD_TEST_CASE" = timeout; then exec sleep 5; fi
    if test "$HIGGSFIELD_TEST_CASE" = recover; then
      printf '{"id":"%s","job_type":"gpt_image_2_6","params":{"prompt":"a harbour"},"status":"running"}\n' "$3"
      exit 0
    fi
    printf '%s\n' '{"id":"fake-job-1","status":"running"}' ;;
  'voices list')
    echo asked >> "$HIGGSFIELD_TEST_WS/voices"
    case $(($(wc -l < "$HIGGSFIELD_TEST_WS/voices"))) in
      1) echo 'Error: Higgsfield API request failed.' >&2; exit 1 ;;
      2) printf '%s\n' '{"items":[{"id":"v-1","name":"Grady","voice_type":"preset"}],"cursor":"next","total":2}' ;;
      3) test "$6" = next || exit 1
         printf '%s\n' '{"items":[{"id":"v-2","name":"Mine","voice_type":"element"}],"cursor":null,"total":2}' ;;
      *) echo 'Error: Higgsfield API request failed.' >&2; exit 1 ;;
    esac ;;
  'generate list') cat "$HIGGSFIELD_TEST_WS/list.json" ;;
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
        .args([
            "--exact",
            "generate::tests::fake_cli_process",
            "--nocapture",
        ])
        .env("VEECUT_HIGGSFIELD", &executable)
        .env("VEECUT_HOME", tmp.path().join("home"))
        .env("HIGGSFIELD_TEST_WS", &ws)
        .env("HIGGSFIELD_TEST_CASE", case)
        .env("HIGGSFIELD_TEST_TOKEN", "allowed")
        .env("TEST_API_KEY", "removed")
        .env("TEST_TOKEN", "removed")
        .env("TEST_SECRET", "removed")
        .env("TEST_PASSWORD", "removed")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(unix)]
#[test]
fn fake_cli_readiness_mapping_and_filtered_environment() {
    for case in ["ready", "signedout", "no-workspace", "failure", "missing"] {
        subprocess(case);
    }
}

#[cfg(unix)]
#[test]
fn fake_cli_asks_again_when_a_try_is_lost_but_creates_once() {
    subprocess("lost");
    subprocess("offline");
}

#[cfg(unix)]
#[test]
fn fake_cli_makes_songs_and_sounds_and_asks_a_failed_question_once_more() {
    subprocess("heard");
}

#[cfg(unix)]
#[test]
fn fake_cli_fractional_quotes_and_default_aspect() {
    subprocess("quote");
}

#[cfg(unix)]
#[test]
fn fake_cli_refuses_each_limit_and_price_change_before_create() {
    subprocess("limits");
}

#[cfg(unix)]
#[test]
fn fake_cli_records_before_wait_and_resumes_after_timeout() {
    subprocess("resume");
}

#[cfg(unix)]
#[test]
fn fake_cli_status_fallback_keeps_original_wait_deadline() {
    subprocess("timeout");
}

#[cfg(unix)]
#[test]
fn fake_cli_recovers_interrupted_creation_once_without_new_spend() {
    subprocess("recover");
}

#[cfg(unix)]
#[test]
fn fake_cli_process() {
    let Ok(case) = std::env::var("HIGGSFIELD_TEST_CASE") else {
        return;
    };
    let hf = Higgsfield::find().expect("fake binary resolved through VEECUT_HIGGSFIELD");
    let ws = Workspace {
        root: std::env::var_os("HIGGSFIELD_TEST_WS").unwrap().into(),
    };
    let job = Job {
        model: IMAGE_MODEL.into(),
        prompt: "a harbour".into(),
        ..Job::default()
    };
    match case.as_str() {
        "ready" => {
            assert_eq!(
                hf.status(),
                Readiness::Ready {
                    plan: "ultra".into(),
                    credits: 4061.35
                }
            );
            assert!(
                !serde_json::to_string(&hf.status())
                    .unwrap()
                    .contains("owner")
            );
        }
        "signedout" => assert_eq!(hf.status(), Readiness::SignedOut),
        "no-workspace" => assert_eq!(hf.status(), Readiness::NoWorkspace),
        "failure" => {
            let Readiness::CheckFailed(message) = hf.status() else {
                panic!("expected check failure")
            };
            assert!(!message.contains("owner@"));
        }
        "lost" => {
            let lines = |name| {
                let text = fs::read_to_string(ws.root.join(name)).unwrap();
                text.lines().count()
            };
            let start = Instant::now();
            assert!(matches!(hf.status(), Readiness::Ready { .. }));
            // The first try sleeps for five seconds and the second is lost.
            assert!(start.elapsed() < Duration::from_secs(4), "waited for it");
            assert!(lines("asked") >= 3);
            let limits = Limits {
                per_job: 40.0,
                per_day: 200.0,
            };
            let (wait, stop) = (Duration::ZERO, Stop::default());
            let error =
                generate(&ws, &hf, &job, 0.75, &limits, wait, &stop, &mut |_| {}).unwrap_err();
            assert!(error.to_string().contains("Could not reach"), "{error:#}");
            assert_eq!(lines("created"), 1, "a request that spends was repeated");
        }
        "offline" => {
            let Readiness::CheckFailed(message) = hf.status() else {
                panic!("expected check failure")
            };
            assert!(message.contains("Could not reach"), "{message}");
            let asked = fs::read_to_string(ws.root.join("asked")).unwrap();
            assert_eq!(asked.lines().count(), TRIES as usize);
        }
        "missing" => {
            let missing = Higgsfield {
                program: ws.root.join("missing"),
                npm: false,
                blocked_shim: false,
            };
            assert_eq!(missing.status(), Readiness::NotInstalled);
            assert!(Higgsfield::resolve(&missing.program).is_none());
        }
        "quote" => {
            assert_eq!(hf.quote(&job).unwrap(), 0.75);
            let canvas = Canvas::new(1080, 1350);
            let prepared = prepare_job(
                &hf,
                Media::Video,
                None,
                "harbour",
                None,
                BTreeMap::new(),
                Some(&canvas),
            )
            .unwrap();
            assert_eq!(prepared.params["aspect_ratio"], "3:4");
            assert_eq!(prepared.params["draft"], "true");
            assert_eq!(prepared.params["duration"], "5");
        }
        "heard" => {
            let given = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
                let own = |(a, b): &(&str, &str)| (a.to_string(), b.to_string());
                pairs.iter().map(own).collect()
            };
            let prepared =
                |media, params| prepare_job(&hf, media, None, "rain", None, given(params), None);
            // Nobody sings under a video unless somebody asks for it.
            let song = prepared(Media::Song, &[("duration", "12")]).unwrap();
            assert_eq!(song.model, SONG_MODEL);
            let quiet = [("duration", "12"), ("force_instrumental", "true")];
            assert_eq!(song.params, given(&quiet));
            let sung = [("duration", "12"), ("lyrics", "la la")];
            let song = prepared(Media::Song, &sung).unwrap();
            assert_eq!(song.params, given(&sung));
            let sound = prepared(Media::Sound, &[]).unwrap();
            assert_eq!(sound.model, SOUND_MODEL);
            assert_eq!(sound.params, given(&[("duration", "3")]));
            let two = prepared(Media::Sound, &[("num_variants", "2")]).unwrap_err();
            assert!(two.to_string().contains("one result"), "{two:#}");
            assert_eq!(hf.media_of(SOUND_MODEL).unwrap(), Some(Media::Sound));
            assert_eq!(hf.media_of("nothing").unwrap(), None);
            assert_eq!(hf.models(Media::Song).unwrap().len(), 1);

            let voices = hf.voices().unwrap();
            let names: Vec<&str> = voices.iter().map(|voice| &*voice.name).collect();
            assert_eq!(names, ["Grady", "Mine"], "every page, after one failure");
            // The next question fails for good: twice more, and no more.
            let error = hf.voices().unwrap_err().to_string();
            assert!(error.contains("Try again in two minutes"), "{error}");
            let asked = fs::read_to_string(ws.root.join("voices")).unwrap();
            assert_eq!(asked.lines().count(), 3 + 3);

            // What spends is never asked again, whatever the answer.
            let limits = Limits {
                per_job: 40.0,
                per_day: 200.0,
            };
            let (wait, stop) = (Duration::ZERO, Stop::default());
            let error =
                generate(&ws, &hf, &sound, 0.75, &limits, wait, &stop, &mut |_| {}).unwrap_err();
            assert!(error.to_string().contains("failed"), "{error:#}");
            let created = fs::read_to_string(ws.root.join("created")).unwrap();
            assert_eq!(created.lines().count(), 1);
            assert!(has_pending_creation(), "it may have been made");
        }
        "limits" => {
            for (accepted, limits, expected) in [
                (
                    0.75,
                    Limits {
                        per_job: 0.5,
                        per_day: 200.0,
                    },
                    "max_credits_per_job",
                ),
                (
                    0.75,
                    Limits {
                        per_job: 40.0,
                        per_day: 0.5,
                    },
                    "max_credits_per_day",
                ),
                (
                    0.5,
                    Limits {
                        per_job: 40.0,
                        per_day: 200.0,
                    },
                    "price changed",
                ),
            ] {
                let error = generate(
                    &ws,
                    &hf,
                    &job,
                    accepted,
                    &limits,
                    Duration::ZERO,
                    &Stop::default(),
                    &mut |_| {},
                )
                .unwrap_err();
                assert!(error.to_string().contains(expected), "{error:#}");
                assert!(!ws.root.join("created").exists());
            }
        }
        "resume" | "timeout" => {
            let result = generate(
                &ws,
                &hf,
                &job,
                0.75,
                &Limits {
                    per_job: 40.0,
                    per_day: 200.0,
                },
                Duration::from_millis(100),
                &Stop::default(),
                &mut |_| {},
            )
            .unwrap();
            assert_eq!(
                result,
                Outcome::Running {
                    job_id: "fake-job-1".into()
                }
            );
            assert_eq!(jobs(&ws).unwrap()[0].status, "pending");
            assert_eq!(spent_today(&config::home()), 0.75);
            assert_eq!(
                fs::read_to_string(ws.root.join("waited"))
                    .unwrap()
                    .lines()
                    .count(),
                1
            );
            fs::write(ws.root.join("resume"), "resume now").unwrap();
            assert_eq!(
                resume(
                    &ws,
                    &hf,
                    "fake-job-1",
                    Duration::from_secs(1),
                    &Stop::default(),
                    &mut |_| {}
                )
                .unwrap(),
                result
            );
            assert_eq!(
                fs::read_to_string(ws.root.join("created"))
                    .unwrap()
                    .lines()
                    .count(),
                1
            );
            assert_eq!(
                fs::read_to_string(ws.root.join("waited"))
                    .unwrap()
                    .lines()
                    .count(),
                2
            );
            let stopped = Stop::default();
            stopped.stop();
            assert_eq!(
                resume(
                    &ws,
                    &hf,
                    "fake-job-1",
                    Duration::from_secs(1),
                    &stopped,
                    &mut |_| {}
                )
                .unwrap(),
                result
            );
        }
        "stale-recovery" => {
            let home = config::home();
            fs::create_dir_all(&home).unwrap();
            fs::write(ws.root.join("list.json"), "[]").unwrap();
            let marker = home.join("higgsfield-create.json");
            let creation = |prompt: &str, at: &str| {
                serde_json::json!({
                    "workspace": ws.root, "job": Job {
                        prompt: prompt.into(), ..job.clone()
                    },
                    "credits": 0.75, "created_at": at, "media": "image",
                    "display_name": "GPT Image 2.6", "job_ids": [],
                })
            };
            fs::write(
                &marker,
                serde_json::to_vec(&creation("request A", "2026-12-11T00:00:00Z")).unwrap(),
            )
            .unwrap();
            let first_session = recovery_candidates(&hf).unwrap().unwrap();
            let second_session = recovery_candidates(&hf).unwrap().unwrap();
            assert_eq!(first_session.creation_id, second_session.creation_id);
            let stored: Value = serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
            assert_eq!(stored["creation_id"], first_session.creation_id);
            reconcile(
                &hf,
                Some(RecoveryConfirmation {
                    creation_id: &first_session.creation_id,
                    choice: "none",
                }),
            )
            .unwrap();
            let replacement =
                serde_json::to_vec(&creation("request B", "2026-12-11T00:00:01Z")).unwrap();
            fs::write(&marker, &replacement).unwrap();
            let stale = reconcile(
                &hf,
                Some(RecoveryConfirmation {
                    creation_id: &second_session.creation_id,
                    choice: "none",
                }),
            )
            .unwrap_err();
            assert!(stale.to_string().contains("changed"), "{stale}");
            let stale_job = reconcile(
                &hf,
                Some(RecoveryConfirmation {
                    creation_id: &second_session.creation_id,
                    choice: "fake-job-1",
                }),
            )
            .unwrap_err();
            assert!(stale_job.to_string().contains("changed"), "{stale_job}");
            assert_eq!(fs::read(&marker).unwrap(), replacement);
            assert_eq!(spent_today(&home), 0.0);
            assert!(jobs(&ws).unwrap().is_empty());
            let fresh = recovery_candidates(&hf).unwrap().unwrap();
            assert_ne!(fresh.creation_id, second_session.creation_id);
            reconcile(
                &hf,
                Some(RecoveryConfirmation {
                    creation_id: &fresh.creation_id,
                    choice: "none",
                }),
            )
            .unwrap();
            assert!(!marker.exists());
        }
        "recover" => {
            let home = config::home();
            fs::create_dir_all(&home).unwrap();
            let pending = PendingCreation {
                creation_id: String::new(),
                workspace: ws.root.clone(),
                job: job.clone(),
                credits: 0.75,
                created_at: (Utc::now() - chrono::Duration::seconds(1)).to_rfc3339(),
                media: Media::Image,
                display_name: "GPT Image 2.6".into(),
                job_ids: vec![],
            };
            let marker = home.join("higgsfield-create.json");
            let row = |id: &str| {
                serde_json::json!({
                    "id":id, "job_type":IMAGE_MODEL, "params":{"prompt":"a harbour"},
                    "created_at":Utc::now().to_rfc3339(), "status":"running",
                })
            };
            let listing = ws.root.join("list.json");
            fs::write(
                &listing,
                serde_json::to_vec(&vec![row("recovered-1")]).unwrap(),
            )
            .unwrap();
            fs::write(&marker, serde_json::to_vec(&pending).unwrap()).unwrap();
            let result = generate(
                &ws,
                &hf,
                &job,
                0.75,
                &Limits {
                    per_job: 40.0,
                    per_day: 200.0,
                },
                Duration::ZERO,
                &Stop::default(),
                &mut |_| {},
            )
            .unwrap();
            assert_eq!(
                result,
                Outcome::Running {
                    job_id: "recovered-1".into()
                }
            );
            assert!(!marker.exists());
            assert!(!ws.root.join("created").exists());
            assert_eq!(spent_today(&home), 0.75);
            assert_eq!(jobs(&ws).unwrap()[0].job_id, "recovered-1");
            // A crash after ledger/history persisted but before marker removal is idempotent.
            fs::write(&marker, serde_json::to_vec(&pending).unwrap()).unwrap();
            assert_eq!(reconcile(&hf, None).unwrap(), vec!["recovered-1"]);
            assert_eq!(spent_today(&home), 0.75);
            assert_eq!(jobs(&ws).unwrap().len(), 1);
            // A refreshed MCP snapshot or a changed request must not spend again after recovery.
            fs::write(&marker, serde_json::to_vec(&pending).unwrap()).unwrap();
            let mut changed = job.clone();
            changed.start_image = Some(ws.root.join("new-snapshot.png"));
            let error = generate(
                &ws,
                &hf,
                &changed,
                0.75,
                &Limits {
                    per_job: 40.0,
                    per_day: 200.0,
                },
                Duration::ZERO,
                &Stop::default(),
                &mut |_| {},
            )
            .unwrap_err();
            assert!(error.to_string().contains("No new job was created"));
            assert!(!ws.root.join("created").exists());
            assert!(!marker.exists());
            assert_eq!(spent_today(&home), 0.75);
            fs::write(
                &listing,
                serde_json::to_vec(&vec![row("candidate-a"), row("candidate-b")]).unwrap(),
            )
            .unwrap();
            fs::write(&marker, serde_json::to_vec(&pending).unwrap()).unwrap();
            assert!(
                reconcile(&hf, None)
                    .unwrap_err()
                    .to_string()
                    .contains("jobs --reconcile")
            );
            assert!(marker.exists());
            let review = recovery_candidates(&hf).unwrap().unwrap();
            assert_eq!(review.candidates.len(), 2);
            assert_eq!(
                reconcile(
                    &hf,
                    Some(RecoveryConfirmation {
                        creation_id: &review.creation_id,
                        choice: "candidate-b",
                    })
                )
                .unwrap(),
                vec!["candidate-b"]
            );
            assert_eq!(spent_today(&home), 1.5);
            assert!(!marker.exists());
            // Same prompt/model with different inputs must not be guessed to be our job.
            let mut mismatch = pending;
            mismatch
                .job
                .params
                .insert("aspect_ratio".into(), "9:16".into());
            fs::write(
                &listing,
                serde_json::to_vec(&vec![row("different-inputs")]).unwrap(),
            )
            .unwrap();
            fs::write(&marker, serde_json::to_vec(&mismatch).unwrap()).unwrap();
            assert!(reconcile(&hf, None).is_err());
            assert!(marker.exists());
            assert_eq!(spent_today(&home), 1.5);
            // Higgsfield's list says by itself that nothing was made, once it surely would show
            // it. A job for the same words shortly before, by another clock, is not explained.
            let now = Utc::now();
            let mut lost = PendingCreation {
                creation_id: String::new(),
                workspace: ws.root.clone(),
                job: job.clone(),
                credits: 0.75,
                created_at: (now - chrono::Duration::seconds(30)).to_rfc3339(),
                media: Media::Image,
                display_name: "GPT Image 2.6".into(),
                job_ids: vec![],
            };
            let mut other = row("somebody-elses");
            other["params"]["prompt"] = "a lighthouse".into();
            let put = |lost: &PendingCreation, rows: &[Value]| {
                fs::write(&marker, serde_json::to_vec(lost).unwrap()).unwrap();
                fs::write(&listing, serde_json::to_vec(rows).unwrap()).unwrap();
            };
            put(&lost, &[other.clone()]);
            let early = reconcile(&hf, None).unwrap_err().to_string();
            assert!(early.contains("in two minutes"), "{early}");
            lost.created_at = (now - chrono::Duration::minutes(3)).to_rfc3339();
            let mut before = row("by-another-clock");
            before["created_at"] = (now - chrono::Duration::minutes(5)).to_rfc3339().into();
            put(&lost, &[other.clone(), before]);
            assert!(reconcile(&hf, None).is_err() && marker.exists());
            put(&lost, &vec![other.clone(); LISTED]);
            assert!(reconcile(&hf, None).is_err(), "the list ends too early");
            let mut known = row("candidate-b");
            known["created_at"] = (now - chrono::Duration::minutes(5)).to_rfc3339().into();
            put(&lost, &[other, known]);
            assert!(reconcile(&hf, None).unwrap().is_empty());
            assert!(!marker.exists());
            assert_eq!(spent_today(&home), 1.5);
            fs::write(&marker, serde_json::to_vec(&mismatch).unwrap()).unwrap();
            // The human can clear a known-no-job marker even while the list is unavailable.
            fs::write(&listing, "not json").unwrap();
            let review = recovery_candidates(&hf).unwrap().unwrap();
            assert!(review.list_error.is_some());
            assert_eq!(
                reconcile(
                    &hf,
                    Some(RecoveryConfirmation {
                        creation_id: &review.creation_id,
                        choice: "not-in-recent-list",
                    })
                )
                .unwrap(),
                vec!["not-in-recent-list"]
            );
            assert_eq!(spent_today(&home), 2.25);
            assert!(!marker.exists());
            fs::write(&marker, serde_json::to_vec(&mismatch).unwrap()).unwrap();
            let review = recovery_candidates(&hf).unwrap().unwrap();
            assert!(
                reconcile(
                    &hf,
                    Some(RecoveryConfirmation {
                        creation_id: &review.creation_id,
                        choice: "none",
                    })
                )
                .unwrap()
                .is_empty()
            );
            assert!(!marker.exists());
        }
        _ => panic!("unknown fake scenario"),
    }
}

#[cfg(unix)]
#[test]
fn hf_recovery_001_stale_session_cannot_clear_new_creation() {
    subprocess("stale-recovery");
}
