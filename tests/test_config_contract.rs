use assert_cmd::cargo_bin_cmd;
use std::process::Output;

fn run_with_config(config: &str, args: &[&str]) -> Output {
    let temp_dir = tempfile::tempdir().unwrap();
    let home = temp_dir.path().join("home");
    let config_home = temp_dir.path().join("xdg");
    std::fs::create_dir(&home).unwrap();
    std::fs::create_dir(&config_home).unwrap();
    let config_path = temp_dir.path().join("dust.toml");
    std::fs::write(&config_path, config).unwrap();

    cargo_bin_cmd!("dust")
        .current_dir(temp_dir.path())
        .env("USERPROFILE", &home)
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", &config_home)
        .args(["-P", "-c", "--config"])
        .arg(&config_path)
        .args(args)
        .output()
        .unwrap()
}

fn assert_conflict(config: &str, args: &[&str], first: &str, second: &str) {
    let output = run_with_config(config, args);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);

    assert!(
        !output.status.success(),
        "expected {first} to conflict with {second}; stdout: {stdout}; stderr: {stderr}"
    );
    assert!(
        stderr.contains(first),
        "missing {first} in stderr: {stderr}"
    );
    assert!(
        stderr.contains(second),
        "missing {second} in stderr: {stderr}"
    );
    assert!(
        stderr.contains("cannot be used with"),
        "unclear conflict message: {stderr}"
    );
    assert!(output.stdout.is_empty(), "unexpected stdout: {stdout}");
}

fn assert_allowed(config: &str, args: &[&str]) {
    let output = run_with_config(config, args);
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(
        output.status.success(),
        "expected configuration and arguments to be allowed; stderr: {stderr}"
    );
    assert!(stderr.is_empty(), "unexpected stderr: {stderr}");
}

#[test]
fn configured_only_dir_conflicts_with_cli_only_file() {
    assert_conflict("only-dir = true", &["-F"], "--only-dir", "--only-file");
}

#[test]
fn configured_only_file_conflicts_with_cli_only_dir() {
    assert_conflict("only-file = true", &["-D"], "--only-file", "--only-dir");
}

#[test]
fn configured_only_dir_and_only_file_conflict_without_cli_flags() {
    assert_conflict(
        "only-dir = true\nonly-file = true",
        &[],
        "--only-dir",
        "--only-file",
    );
}

#[test]
fn configured_depth_conflicts_with_cli_file_types() {
    assert_conflict("depth = 2", &["-t"], "--depth", "--file-types");
}

#[test]
fn configured_only_dir_conflicts_with_cli_file_types() {
    assert_conflict("only-dir = true", &["-t"], "--only-dir", "--file-types");
}

#[test]
fn configured_invert_filter_conflicts_with_cli_file_types() {
    assert_conflict(
        r"invert-filter = ['\.tmp$']",
        &["-t"],
        "--invert-filter",
        "--file-types",
    );
}

#[test]
fn configured_only_dir_and_cli_only_dir_are_allowed() {
    assert_allowed("only-dir = true", &["-D"]);
}

#[test]
fn configured_only_file_and_cli_only_file_are_allowed() {
    assert_allowed("only-file = true", &["-F"]);
}

#[test]
fn disabled_configured_only_dir_does_not_conflict_with_cli_only_file() {
    assert_allowed("only-dir = false", &["-F"]);
}

#[test]
fn disabled_configured_only_file_does_not_conflict_with_cli_only_dir() {
    assert_allowed("only-file = false", &["-D"]);
}

#[test]
fn configured_depth_and_cli_depth_are_allowed() {
    assert_allowed("depth = 2", &["--depth", "1"]);
}

#[test]
fn configured_invert_filter_conflicts_with_cli_filter() {
    assert_conflict(
        r"invert-filter = ['\.tmp$']",
        &["--filter", r"\.rs$"],
        "--invert-filter",
        "--filter",
    );
}

#[test]
fn configured_invert_filter_and_cli_invert_filter_are_allowed() {
    assert_allowed(
        r"invert-filter = ['\.tmp$']",
        &["--invert-filter", r"\.bak$"],
    );
}
