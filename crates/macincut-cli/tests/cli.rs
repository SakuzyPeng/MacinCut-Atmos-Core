use serde_json::Value;
use std::{
    ffi::OsStr,
    fs,
    path::Path,
    process::{Command, Output},
};

fn cli<S: AsRef<OsStr>>(cwd: &Path, args: &[S]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_macincut"))
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap()
}
fn temp() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("原 音.mp4"),
        include_bytes!("../../macincut-core/tests/fixtures/moving.mp4"),
    )
    .unwrap();
    dir
}
#[test]
fn sample_time_json_and_dry_run() {
    let d = temp();
    let root = d.path();
    let mut args = vec![
        "cut",
        "原 音.mp4",
        "-o",
        "clip.m4a",
        "--start",
        "00:00:00.1",
        "--duration",
        "0.0125",
        "--json",
        "--dry-run",
    ];
    let preview = cli(root, &args);
    assert!(preview.status.success());
    assert!(!root.join("clip.m4a").exists());
    let plan: Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(plan["data"]["requested"]["start"], 4800);
    assert_eq!(plan["data"]["duration_samples"], 600);
    args.pop();
    let result = cli(root, &args);
    assert!(result.status.success());
    let report: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["data"]["plan"], plan["data"]);
    assert_eq!(report["data"]["verified"], true);
    let keep = fs::read(root.join("clip.m4a")).unwrap();
    assert!(!cli(root, &args).status.success());
    args.extend(["--force", "--max-preroll", "0.001"]);
    assert!(!cli(root, &args).status.success());
    assert_eq!(fs::read(root.join("clip.m4a")).unwrap(), keep);
    assert_eq!(fs::read_dir(root).unwrap().count(), 2);
}

#[test]
fn refuses_aliases_invalid_ranges_and_transcoding() {
    let d = temp();
    let root = d.path();
    fs::hard_link(root.join("原 音.mp4"), root.join("alias.mp4")).unwrap();
    for (out, extra) in [
        ("原 音.mp4", vec![]),
        ("alias.mp4", vec![]),
        ("bad.ec3", vec![]),
        ("bad.ac4", vec!["--mode", "exact"]),
        ("bad.mp4", vec!["--start", "00:60:20"]),
        ("bad.mp4", vec!["--start", "-1"]),
        ("bad.mp4", vec!["--duration", "0"]),
        ("bad.mp4", vec!["--end", "12345678"]),
        ("bad.mp4", vec!["--start", "0.1", "--start-sample", "4"]),
    ] {
        let mut args = vec!["cut", "原 音.mp4", "-o", out, "--force"];
        args.extend(extra);
        assert!(!cli(root, &args).status.success(), "{args:?}");
    }
    assert_eq!(fs::read_dir(root).unwrap().count(), 2);
    assert!(same_file::is_same_file(root.join("原 音.mp4"), root.join("alias.mp4")).unwrap());
}
#[test]
fn raw_header_roundtrip_and_atomic_replace() {
    let d = temp();
    let root = d.path();
    fs::write(root.join("clip.ac4"), b"old").unwrap();
    let result = cli(
        root,
        &[
            "cut",
            "原 音.mp4",
            "-o",
            "clip.ac4",
            "--start-sample",
            "5040",
            "--end-sample",
            "8400",
            "--force",
        ],
    );
    assert!(result.status.success());
    let out = cli(root, &["inspect", "clip.ac4", "--json"]);
    let info: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(info["data"][0]["access_units"], 2);
    assert_eq!(info["data"][0]["duration_samples"], 4096);
}

#[test]
fn concat_manifest_roundtrip_and_alias_protection() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let data = include_bytes!("../../macincut-core/tests/fixtures/moving.ac4");
    fs::create_dir(root.join("media")).unwrap();
    fs::write(root.join("media/input.ac4"), data).unwrap();
    fs::write(root.join("media/edit.json"),r#"{"segments":[{"input":"input.ac4","end_sample":8192},{"input":"input.ac4","start_sample":8192}]}"#).unwrap();
    let mut args = vec![
        "concat",
        "--manifest",
        "media/edit.json",
        "-o",
        "out.ac4",
        "--json",
        "--dry-run",
    ];
    let preview = cli(root, &args);
    assert!(preview.status.success(), "{:?}", preview);
    assert!(!root.join("out.ac4").exists());
    let result: Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(result["data"]["segments"][1]["output_start_sample"], 8192);
    args.pop();
    assert!(cli(root, &args).status.success());
    assert_eq!(fs::read(root.join("out.ac4")).unwrap(), data);
    assert!(!cli(root, &args).status.success());
    args[4] = "alias.ac4";
    args.push("--force");
    fs::hard_link(root.join("media/input.ac4"), root.join("alias.ac4")).unwrap();
    assert!(!cli(root, &args).status.success());
    assert_eq!(fs::read(root.join("alias.ac4")).unwrap(), data);
    assert_eq!(fs::read_dir(root).unwrap().count(), 3);
}

#[test]
fn concat_requires_explicit_padding_and_preserves_destinations_on_failure() {
    let d = temp();
    let root = d.path();
    let data = include_bytes!("../../macincut-core/tests/fixtures/48000-2ch.ec3");
    fs::write(root.join("tone.ec3"), data).unwrap();
    fs::write(root.join("list.json"),r#"{"segments":[{"input":"tone.ec3","end":0.03},{"input":"tone.ec3","start":"0.064","end_sample":4608}]}"#).unwrap();
    let mut args = vec!["concat", "--manifest", "list.json", "-o", "joined.ec3"];
    assert!(!cli(root, &args).status.success());
    args.push("--aligned");
    assert!(cli(root, &args).status.success());
    assert_eq!(
        fs::read(root.join("joined.ec3")).unwrap(),
        [&data[..768], &data[1536..2304]].concat()
    );
    fs::write(root.join("old.m4a"), b"keep").unwrap();
    let before = fs::read_dir(root).unwrap().count();
    for second in ["原 音.mp4", "tone.ec3"] {
        let args = [
            "concat",
            "原 音.mp4",
            second,
            "-o",
            "old.m4a",
            "--force",
            "--aligned",
        ];
        assert!(!cli(root, &args).status.success());
        assert_eq!(fs::read(root.join("old.m4a")).unwrap(), b"keep");
        assert_eq!(fs::read_dir(root).unwrap().count(), before);
    }
}

#[test]
fn concat_copies_joc_payloads_without_decoder_or_encoder() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let raw = include_bytes!("../../macincut-core/tests/fixtures/seek-history.ec3");
    fs::write(root.join("j.ec3"), raw).unwrap();
    fs::create_dir(root.join("scratch")).unwrap();
    fs::write(root.join("edits.json"),r#"{"segments":[{"input":"j.ec3","end_sample":138240},{"input":"j.ec3","start_sample":138240}]}"#).unwrap();
    let out = cli(
        root,
        &[
            "concat",
            "--manifest",
            "edits.json",
            "-o",
            "out.ec3",
            "--scratch-dir",
            "scratch",
            "--json",
        ],
    );
    assert!(out.status.success(), "{:?}", out);
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["data"]["duration_samples"], 147456);
    assert_eq!(fs::read(root.join("out.ec3")).unwrap(), raw);
    assert_eq!(fs::read_dir(root.join("scratch")).unwrap().count(), 0);
}

#[test]
fn frame_alignment_back_to_zero_is_an_error_before_publication() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path();
    fs::write(
        dir.join("source.ec3"),
        include_bytes!("../../macincut-core/tests/fixtures/offset-flat7.ec3"),
    )
    .unwrap();
    fs::write(dir.join("clip.ec3"), b"existing").unwrap();
    let mut args = vec![
        "cut",
        "source.ec3",
        "-o",
        "clip.ec3",
        "--start-sample",
        "3072",
        "--force",
        "--json",
    ];
    for _ in 0..2 {
        let result = cli(dir, &args);
        assert_eq!(result.status.code(), Some(2));
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(report["kind"], "error");
        let message = report["data"].as_str().unwrap();
        assert!(message.contains("track start") && message.contains("3072 samples (0.064000 s)"));
        assert_eq!(fs::read(dir.join("clip.ec3")).unwrap(), b"existing");
        args.push("--dry-run");
    }
}
