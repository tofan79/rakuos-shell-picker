use super::*;
use std::os::unix::fs::PermissionsExt;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join("rakuos-shell-picker-tests")
        .join("failure-log")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn operation(home: &Path) -> Operation {
    Operation::begin("hyprland", Some("noctalia"), "dms", home)
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn logs_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".log"))
        .collect();
    names.sort();
    names
}

#[test]
fn operation_ids_are_eight_hex_digits_and_differ() {
    let a = new_operation_id();
    let b = new_operation_id();
    assert_eq!(a.len(), 8, "{a}");
    assert!(a.chars().all(|c| c.is_ascii_hexdigit()), "{a}");
    assert_ne!(a, b);
}

#[test]
fn the_home_directory_is_shortened() {
    let home = Path::new("/home/tester");
    assert_eq!(
        redact("cannot read /home/tester/.config/dms/config.json", home),
        "cannot read ~/.config/dms/config.json"
    );
}

#[test]
fn values_after_secret_names_are_masked() {
    let home = Path::new("/home/tester");
    for (input, expected) in [
        ("token=abc123 next", "token=<redacted> next"),
        ("PASSWORD: hunter2", "PASSWORD: <redacted>"),
        (
            r#"{"api_key": "xyz789", "ok": 1}"#,
            r#"{"api_key": "<redacted>", "ok": 1}"#,
        ),
        ("GET /x?token=abc&y=1", "GET /x?token=<redacted>&y=1"),
        ("Authorization: Bearer abc.def", "Authorization: <redacted>"),
        (
            "sent Bearer abc123 to host",
            "sent Bearer <redacted> to host",
        ),
    ] {
        assert_eq!(redact(input, home), expected, "input: {input}");
    }
}

#[test]
fn ordinary_sentences_are_left_alone() {
    let home = Path::new("/home/tester");
    for line in [
        "polkit authentication failed for stage 2",
        "stage 1 failed (exit status: 1)",
        "starting Dux Shell back",
        "the token expired, try again",
        "password:",
    ] {
        assert_eq!(redact(line, home), line);
    }
}

#[test]
fn non_ascii_text_survives_masking() {
    let home = Path::new("/home/tester");
    assert_eq!(
        redact("gagal — token=rahasia sudah", home),
        "gagal — token=<redacted> sudah"
    );
}

#[test]
fn control_characters_are_dropped_and_long_lines_are_cut() {
    let home = Path::new("/home/tester");
    let colored = clean("a\u{1b}[31mred\u{1b}[0m\r", home);
    assert!(
        !colored.contains('\u{1b}') && !colored.contains('\r'),
        "{colored:?}"
    );

    let long = clean(&"x".repeat(2_000), home);
    assert!(long.chars().count() < MAX_LINE_CHARS + 60, "{}", long.len());
    assert!(long.contains("more characters omitted"));
}

#[test]
fn a_failure_is_written_private_and_complete() {
    let root = scratch("write");
    let home = root.join("home");
    let logs = home.join(".local/state/rakuos/shell-picker/logs");

    let mut op = operation(&home);
    op.note("backing up your configuration");
    op.note(&format!("saved in {}/backups/x", home.display()));
    op.note("starting dms");
    let path = op
        .record(&logs, "start", "start: dms did not come up. token=abc123")
        .unwrap();

    assert_eq!(path.parent().unwrap(), logs.join("dms"));
    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(&logs.join("dms")), 0o700);

    let body = fs::read_to_string(&path).unwrap();
    assert!(body.contains(&format!("operation : {}", op.id())), "{body}");
    assert!(body.contains("shell     : dms"), "{body}");
    assert!(body.contains("compositor: hyprland"), "{body}");
    assert!(body.contains("from      : noctalia"), "{body}");
    assert!(body.contains("saved in ~/backups/x"), "{body}");
    assert!(body.contains("result     failed at stage=start"), "{body}");
    assert!(
        !body.contains(home.to_str().unwrap()),
        "home leaked: {body}"
    );
    assert!(!body.contains("abc123"), "secret leaked: {body}");

    let meta_path = path.with_extension("toml");
    assert_eq!(mode(&meta_path), 0o600);
    let meta: Metadata = toml::from_str(&fs::read_to_string(&meta_path).unwrap()).unwrap();
    assert_eq!(meta.operation_id, op.id());
    assert_eq!(meta.shell, "dms");
    assert_eq!(meta.stage, "start");
    assert_eq!(meta.result, "failed");
    assert_eq!(meta.from.as_deref(), Some("noctalia"));
    assert!(!meta.error.contains("abc123"), "{}", meta.error);
}

#[test]
fn a_huge_trace_keeps_its_beginning_and_its_end() {
    let root = scratch("huge");
    let home = root.join("home");
    let mut op = operation(&home);
    for n in 0..1_000 {
        op.note(&format!("line {n}"));
    }
    let path = op.record(&root.join("logs"), "install", "boom").unwrap();
    let body = fs::read_to_string(&path).unwrap();

    assert!(body.contains("] line 0\n"));
    assert!(body.contains("] line 49\n"));
    assert!(body.contains("] line 999\n"));
    assert!(body.contains("500 lines omitted"), "{body}");
    assert!(!body.contains("] line 500\n"));
    assert!(
        body.lines().count() < MAX_LINES + 30,
        "{}",
        body.lines().count()
    );
}

#[test]
fn rotation_keeps_the_newest_ten_and_nothing_else_is_touched() {
    let dir = scratch("rotate");
    for n in 1..=12 {
        let stem = format!("202610{n:02}T000000Z");
        fs::write(dir.join(format!("{stem}.log")), "log").unwrap();
        fs::write(dir.join(format!("{stem}.toml")), "meta").unwrap();
    }
    // Neither of these is named like a failure log, so rotation must not see them.
    fs::write(dir.join("notes.txt"), "keep").unwrap();
    fs::write(dir.join("20261001.log"), "keep").unwrap();

    assert_eq!(rotate(&dir, KEEP).unwrap(), 2);

    for gone in ["20261001T000000Z", "20261002T000000Z"] {
        assert!(!dir.join(format!("{gone}.log")).exists(), "{gone}.log");
        assert!(!dir.join(format!("{gone}.toml")).exists(), "{gone}.toml");
    }
    assert!(dir.join("20261003T000000Z.log").exists());
    assert!(dir.join("20261012T000000Z.toml").exists());
    assert!(dir.join("notes.txt").exists());
    assert!(dir.join("20261001.log").exists());
}

#[test]
fn only_names_a_failure_log_would_have_are_recognised() {
    assert!(is_failure_stem("20261002T183102Z"));
    assert!(is_failure_stem("20261002T183102Z_02"));
    assert!(!is_failure_stem("20261002T183102Z_x"));
    assert!(!is_failure_stem("20261002T183102Z_"));
    assert!(!is_failure_stem("20261002T183102"));
    assert!(!is_failure_stem("notes"));
}

#[test]
fn many_failures_rotate_and_never_overwrite_each_other() {
    let root = scratch("many");
    let home = root.join("home");
    let logs = root.join("logs");

    // Twelve in a row land inside a second or two, which is exactly the case the
    // `_02`, `_03` suffix exists for.
    let mut last = PathBuf::new();
    for n in 0..12 {
        let op = operation(&home);
        last = op.record(&logs, "start", &format!("failure {n}")).unwrap();
    }
    assert_eq!(logs_in(&logs.join("dms")).len(), KEEP);
    assert!(last.exists(), "the newest failure must survive rotation");
    assert!(fs::read_to_string(&last).unwrap().contains("failure 11"));

    // Another shell has its own ten.
    let other = Operation::begin("hyprland", None, "noctalia", &home);
    other.record(&logs, "stop", "nope").unwrap();
    assert_eq!(logs_in(&logs.join("noctalia")).len(), 1);
    assert_eq!(logs_in(&logs.join("dms")).len(), KEEP);
}

#[test]
fn paths_under_home_are_shown_with_a_tilde() {
    let home = Path::new("/home/tester");
    assert_eq!(
        display_path(Path::new("/home/tester/.local/state/x.log"), home),
        "~/.local/state/x.log"
    );
    assert_eq!(display_path(Path::new("/tmp/x.log"), home), "/tmp/x.log");
}
