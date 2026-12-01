use assert_cmd::cargo_bin_cmd;
use chrono::{Local, TimeZone};
use std::ffi::OsStr;
use std::fs::{FileTimes, OpenOptions};
use std::str;

/**
 * This file contains tests that test a substring of the output using '.contains'
 *
 * These tests should be the same cross platform
 */

fn build_command<T: AsRef<OsStr>>(command_args: Vec<T>) -> String {
    let mut cmd = cargo_bin_cmd!("dust");

    // Hide progress bar
    cmd.arg("-P");

    for p in command_args {
        cmd.arg(p);
    }
    let finished = &cmd.unwrap();
    assert_eq!(str::from_utf8(&finished.stderr).unwrap(), "");
    str::from_utf8(&finished.stdout).unwrap().into()
}

#[test]
fn test_filetime_output_uses_unix_timestamp() {
    let temp_dir = tempfile::tempdir().unwrap();
    std::fs::write(temp_dir.path().join("recent.txt"), b"recent").unwrap();

    let mut cmd = cargo_bin_cmd!("dust");
    let output = cmd
        .arg("-P")
        .arg("-c")
        .arg("--filetime")
        .arg("modified")
        .arg(temp_dir.path())
        .unwrap();

    assert!(
        output.status.success(),
        "{}",
        str::from_utf8(&output.stderr).unwrap()
    );
}

#[test]
fn test_mtime_filter_uses_unix_timestamp() {
    let temp_dir = tempfile::tempdir().unwrap();
    let file_path = temp_dir.path().join("yesterday.txt");
    std::fs::write(&file_path, b"yesterday").unwrap();

    let yesterday = Local::now().date_naive().pred_opt().unwrap();
    let yesterday_noon = Local
        .from_local_datetime(&yesterday.and_hms_opt(12, 0, 0).unwrap())
        .single()
        .unwrap();
    let file = OpenOptions::new().write(true).open(&file_path).unwrap();
    file.set_times(FileTimes::new().set_modified(yesterday_noon.into()))
        .unwrap();

    let mut cmd = cargo_bin_cmd!("dust");
    let output = cmd
        .arg("-P")
        .arg("-c")
        .arg("--mtime")
        .arg("0")
        .arg(temp_dir.path())
        .unwrap();

    assert!(output.status.success());
    assert!(
        str::from_utf8(&output.stdout)
            .unwrap()
            .contains("yesterday.txt")
    );
}

#[cfg(unix)]
#[test]
fn test_json_output_with_non_utf8_file_name() {
    use std::os::unix::ffi::OsStrExt;

    let temp_dir = tempfile::tempdir().unwrap();
    let bad_name = temp_dir.path().join(OsStr::from_bytes(b"bad\xffname"));
    if std::fs::write(bad_name, b"x").is_err() {
        return;
    }

    let output = build_command(vec![OsStr::new("-j"), temp_dir.path().as_os_str()]);
    serde_json::from_str::<serde_json::Value>(&output).unwrap();
    assert!(output.contains("bad\u{FFFD}name"));
}

// We can at least test the file names are there
#[test]
pub fn test_basic_output() {
    let output = build_command(vec!["tests/test_dir/"]);

    assert!(output.contains(" ┌─┴ "));
    assert!(output.contains("test_dir "));
    assert!(output.contains("  ┌─┴ "));
    assert!(output.contains("many "));
    assert!(output.contains("    ├── "));
    assert!(output.contains("hello_file"));
    assert!(output.contains("     ┌── "));
    assert!(output.contains("a_file "));
}

#[test]
pub fn test_output_no_bars_means_no_excess_spaces() {
    let output = build_command(vec!["-b", "tests/test_dir/"]);
    // If bars are not being shown we don't need to pad the output with spaces
    assert!(output.contains("many"));
    assert!(!output.contains("many    "));
}

#[test]
pub fn test_reverse_flag() {
    let output = build_command(vec!["-r", "-c", "tests/test_dir/"]);
    assert!(output.contains(" └─┬ test_dir "));
    assert!(output.contains("  └─┬ many "));
    assert!(output.contains("    ├── hello_file"));
    assert!(output.contains("    └── a_file "));
}

#[test]
pub fn test_d_flag_works() {
    // We should see the top level directory but not the sub dirs / files:
    let output = build_command(vec!["-d", "1", "tests/test_dir/"]);
    assert!(!output.contains("hello_file"));
}

#[test]
pub fn test_d0_works_on_multiple() {
    // We should see the top level directory but not the sub dirs / files:
    let output = build_command(vec!["-d", "0", "tests/test_dir/", "tests/test_dir2"]);
    assert!(output.contains("test_dir "));
    assert!(output.contains("test_dir2"));
}

#[test]
pub fn test_threads_flag_works() {
    let output = build_command(vec!["-T", "1", "tests/test_dir/"]);
    assert!(output.contains("hello_file"));
}

#[test]
pub fn test_d_flag_works_and_still_recurses_down() {
    // We had a bug where running with '-d 1' would stop at the first directory and the code
    // would fail to recurse down
    let output = build_command(vec!["-d", "1", "-f", "-c", "tests/test_dir2/"]);
    assert!(output.contains("1   ┌── dir"));
    assert!(output.contains("4 ┌─┴ test_dir2"));
}

// Check against directories and files whose names are substrings of each other
#[test]
pub fn test_ignore_dir() {
    let output = build_command(vec!["-c", "-X", "dir_substring", "tests/test_dir2/"]);
    assert!(!output.contains("dir_substring"));
}

#[test]
pub fn test_ignore_all_in_file() {
    let output = build_command(vec![
        "-c",
        "-I",
        "tests/test_dir_hidden_entries/.hidden_file",
        "tests/test_dir_hidden_entries/",
    ]);
    assert!(output.contains(" test_dir_hidden_entries"));
    assert!(!output.contains(".secret"));
}

#[test]
pub fn test_ignore_all_in_file_rejects_invalid_regex() {
    let temp_dir = tempfile::tempdir().unwrap();
    let ignore_file = temp_dir.path().join("ignore");
    std::fs::write(&ignore_file, "[secret\n^other$\n").unwrap();

    let mut cmd = cargo_bin_cmd!("dust");
    cmd.arg("-P")
        .arg("-I")
        .arg(&ignore_file)
        .arg("tests/test_dir_hidden_entries/");
    let finished = cmd.output().unwrap();

    assert_eq!(finished.status.code(), Some(1));
    let stderr = str::from_utf8(&finished.stderr).unwrap();
    assert!(stderr.contains("Ignoring bad value for regex"), "{stderr}");
    assert!(stderr.contains("[secret"), "{stderr}");
}

#[test]
pub fn test_files_from_flag_file() {
    let output = build_command(vec![
        "--files-from",
        "tests/test_dir_files_from/files_from.txt",
    ]);
    assert!(output.contains("a_file"));
    assert!(output.contains("hello_file"));
}

#[test]
pub fn test_files0_from_flag_file() {
    let output = build_command(vec![
        "--files0-from",
        "tests/test_dir_files_from/files0_from.txt",
    ]);
    assert!(output.contains("a_file"));
    assert!(output.contains("hello_file"));
}

#[test]
pub fn test_files_from_flag_stdin() {
    let mut cmd = cargo_bin_cmd!("dust");
    cmd.arg("-P").arg("--files-from").arg("-");
    let input = b"tests/test_dir_files_from/a_file\ntests/test_dir_files_from/hello_file\n";
    cmd.write_stdin(input.as_ref());
    let finished = &cmd.unwrap();
    let stderr = std::str::from_utf8(&finished.stderr).unwrap();
    assert_eq!(stderr, "");
    let output = std::str::from_utf8(&finished.stdout).unwrap();
    assert!(output.contains("a_file"));
    assert!(output.contains("hello_file"));
}

#[test]
pub fn test_files_from_ignores_empty_lines() {
    let mut cmd = cargo_bin_cmd!("dust");
    cmd.arg("-P").arg("--files-from").arg("-");
    let input = b"tests/test_dir_files_from/a_file\n\ntests/test_dir_files_from/hello_file\n";
    cmd.write_stdin(input.as_ref());
    let finished = &cmd.unwrap();
    let stderr = str::from_utf8(&finished.stderr).unwrap();
    assert_eq!(stderr, "");
    let output = str::from_utf8(&finished.stdout).unwrap();
    assert!(output.contains("a_file"));
    assert!(output.contains("hello_file"));
}

#[test]
pub fn test_cli_paths_ignore_empty_arguments() {
    let output = build_command(vec![
        "-b",
        "-c",
        "-d",
        "0",
        "tests/test_dir_files_from/a_file",
        "",
        "tests/test_dir_files_from/hello_file",
    ]);
    assert!(output.contains("a_file"));
    assert!(output.contains("hello_file"));
}

#[test]
pub fn test_files0_from_flag_stdin() {
    let mut cmd = cargo_bin_cmd!("dust");
    cmd.arg("-P").arg("--files0-from").arg("-");
    let input = b"tests/test_dir_files_from/a_file\0tests/test_dir_files_from/hello_file\0";
    cmd.write_stdin(input.as_ref());
    let finished = &cmd.unwrap();
    let stderr = std::str::from_utf8(&finished.stderr).unwrap();
    assert_eq!(stderr, "");
    let output = std::str::from_utf8(&finished.stdout).unwrap();
    assert!(output.contains("a_file"));
    assert!(output.contains("hello_file"));
}

#[test]
pub fn test_with_bad_param() {
    let mut cmd = cargo_bin_cmd!("dust");
    cmd.arg("-P").arg("bad_place");
    let output_error = cmd.unwrap_err();
    let result = output_error.as_output().unwrap();
    let stderr = str::from_utf8(&result.stderr).unwrap();
    assert!(stderr.contains("No such file or directory"));
}

#[test]
pub fn test_hidden_flag() {
    // Check we can see the hidden file normally
    let output = build_command(vec!["-c", "tests/test_dir_hidden_entries/"]);
    assert!(output.contains(".hidden_file"));
    assert!(output.contains("┌─┴ test_dir_hidden_entries"));

    // Check that adding the '-h' flag causes us to not see hidden files
    let output = build_command(vec!["-c", "-i", "tests/test_dir_hidden_entries/"]);
    assert!(!output.contains(".hidden_file"));
    assert!(output.contains("┌── test_dir_hidden_entries"));
}

#[test]
pub fn test_number_of_files() {
    // Check we can see the hidden file normally
    let output = build_command(vec!["-c", "-f", "tests/test_dir"]);
    assert!(output.contains("1     ┌── a_file "));
    assert!(output.contains("1     ├── hello_file"));
    assert!(output.contains("2   ┌─┴ many"));
    assert!(output.contains("2 ┌─┴ test_dir"));
}

#[test]
pub fn test_show_files_by_type() {
    // Check we can list files by type
    let output = build_command(vec!["-c", "-t", "tests"]);
    assert!(output.contains(" .unicode"));
    assert!(output.contains(" .japan"));
    assert!(output.contains(" .rs"));
    assert!(output.contains(" (no extension)"));
    assert!(output.contains("┌─┴ (total)"));
}

#[test]
#[cfg(target_family = "unix")]
pub fn test_show_files_only() {
    let output = build_command(vec!["-c", "-F", "tests/test_dir"]);
    assert!(output.contains("a_file"));
    assert!(output.contains("hello_file"));
    assert!(!output.contains("many"));
}

#[test]
pub fn test_output_skip_total() {
    let output = build_command(vec![
        "--skip-total",
        "tests/test_dir/many/hello_file",
        "tests/test_dir/many/a_file",
    ]);
    assert!(output.contains("hello_file"));
    assert!(!output.contains("(total)"));
}

#[test]
pub fn test_output_screen_reader() {
    let output = build_command(vec!["--screen-reader", "-c", "tests/test_dir/"]);
    println!("{}", output);
    assert!(output.contains("test_dir   0"));
    assert!(output.contains("many       1"));
    assert!(output.contains("hello_file 2"));
    assert!(output.contains("a_file     2"));

    // Verify no 'symbols' reported by screen reader
    assert!(!output.contains('│'));

    for block in ['█', '▓', '▒', '░'] {
        assert!(!output.contains(block));
    }
}

#[test]
pub fn test_show_files_by_regex_match_lots() {
    // Check we can see '.rs' files in the tests directory
    let output = build_command(vec!["-c", "-e", "\\.rs$", "tests"]);
    assert!(output.contains(" ┌─┴ tests"));
    assert!(!output.contains("0B ┌── tests"));
    assert!(!output.contains("0B ┌─┴ tests"));
}

#[test]
pub fn test_show_files_by_regex_match_nothing() {
    // Check there are no files named: '.match_nothing' in the tests directory
    let output = build_command(vec!["-c", "-e", "match_nothing$", "tests"]);
    assert!(output.contains("0B ┌── tests"));
}

#[test]
pub fn test_show_files_by_regex_match_multiple() {
    let output = build_command(vec![
        "-c",
        "-e",
        "test_dir_hidden",
        "-e",
        "test_dir2",
        "-n",
        "100",
        "tests",
    ]);
    assert!(output.contains("test_dir2"));
    assert!(output.contains("test_dir_hidden"));
    assert!(!output.contains("many")); // We do not find the 'many' folder in the 'test_dir' folder
}

#[test]
pub fn test_show_files_by_invert_regex() {
    let output = build_command(vec!["-c", "-f", "-v", "e", "tests/test_dir2"]);
    // There are 0 files without 'e' in the name
    assert!(output.contains("0 ┌── test_dir2"));

    let output = build_command(vec!["-c", "-f", "-v", "a", "tests/test_dir2"]);
    // There are 2 files without 'a' in the name
    assert!(output.contains("2 ┌─┴ test_dir2"));

    // There are 4 files in the test_dir2 hierarchy
    let output = build_command(vec!["-c", "-f", "-v", "match_nothing$", "tests/test_dir2"]);
    assert!(output.contains("4 ┌─┴ test_dir2"));
}

#[test]
pub fn test_show_files_by_invert_regex_match_multiple() {
    // We ignore test_dir2 & test_dir_unicode, leaving the test_dir folder
    // which has the 'many' folder inside
    let output = build_command(vec![
        "-c",
        "-v",
        "test_dir2",
        "-v",
        "test_dir_unicode",
        "-n",
        "100",
        "tests",
    ]);
    assert!(!output.contains("test_dir2"));
    assert!(!output.contains("test_dir_unicode"));
    assert!(output.contains("many"));
}

#[test]
pub fn test_no_color() {
    let output = build_command(vec!["-c"]);
    // Red is 31
    assert!(!output.contains("\x1B[31m"));
    assert!(!output.contains("\x1B[0m"));
}

#[test]
pub fn test_force_color() {
    let output = build_command(vec!["-C"]);
    // Red is 31
    assert!(output.contains("\x1B[31m"));
    assert!(output.contains("\x1B[0m"));
}

#[test]
pub fn test_collapse() {
    let output = build_command(vec!["--collapse", "many", "tests/test_dir/"]);
    assert!(output.contains("many"));
    assert!(!output.contains("hello_file"));
}

// Unix only: on windows the metadata time is a FILETIME (100ns ticks since
// 1601), not a unix epoch, so `-m` panics in get_pretty_file_modified_time.
// That is pre-existing and unrelated to this fix.
#[cfg(target_family = "unix")]
#[test]
pub fn test_show_files_by_type_with_filetime() {
    // When grouping by file type and showing file times, the 'size' of a group is
    // a timestamp: it must be the newest file's time, not the sum of the times.
    use std::fs::File;
    use std::time::{Duration, UNIX_EPOCH};

    let dir = tempfile::Builder::new().tempdir().unwrap();

    // Midday UTC, so the year is the same in every timezone
    for epoch_seconds in [1593604800, 1625140800, 1656676800] {
        let file = File::create(dir.path().join(format!("{epoch_seconds}.log"))).unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(epoch_seconds))
            .unwrap();
    }

    let output = build_command(vec!["-c", "-t", "-m", "m", dir.path().to_str().unwrap()]);

    // 1656676800 is 2022-07-01, the newest of the three
    assert!(output.contains("2022-07-0"), "{output}");
    assert!(!output.contains("2020-07-0"), "{output}");
    assert!(!output.contains("2021-07-0"), "{output}");
}

#[test]
pub fn test_handle_duplicate_names() {
    // Check that even if we run on a multiple directories with the same name
    // we still show the distinct parent dir in the output
    let output = build_command(vec![
        "tests/test_dir_matching/dave/dup_name",
        "tests/test_dir_matching/andy/dup_name",
        "ci",
    ]);
    assert!(output.contains("andy"));
    assert!(output.contains("dave"));
    assert!(output.contains("ci"));
    assert!(output.contains("dup_name"));
    assert!(!output.contains("test_dir_matching"));
}

#[test]
pub fn test_handle_duplicate_names_only_dir() {
    // Duplicate top level names are renamed to e.g. "dup_name(dave)", which is
    // not a real path, so --only-dir must not check those names on disk
    let output = build_command(vec![
        "-D",
        "tests/test_dir_matching/dave/dup_name",
        "tests/test_dir_matching/andy/dup_name",
    ]);
    assert!(output.contains("andy"), "{output}");
    assert!(output.contains("dave"), "{output}");
}

// macOS firmlinks (and Linux bind mounts) expose one directory at two paths.
// `--ignore-directory /Users` must not walk that directory again via
// `/System/Volumes/Data/Users`, which is what prompts for Desktop access.
//
// Upstream Linux CI runs this through `cross test` in Docker, where
// unprivileged user namespaces are often blocked. That is an environment
// limit, not a product failure: skip it. A real miss (the alias was walked)
// still fails. The always-on check is
// `dir_walker::tests::test_walk_omits_directory_with_ignored_inode`.
#[cfg(target_os = "linux")]
#[test]
fn test_ignore_directory_skips_same_inode_alias() {
    let dust = assert_cmd::cargo::cargo_bin("dust");
    // No `set -e`: a mount failure must be visible here, and cleanup must
    // not turn a finished scan into a failed process.
    let script = format!(
        r#"root=$(mktemp -d)
cleanup() {{
  umount "$root/tree/Users" 2>/dev/null || true
  umount "$root/tree/System/Volumes/Data" 2>/dev/null || true
  rm -rf "$root" || true
}}
trap cleanup EXIT
mkdir -p "$root/data/Users/alice/Desktop" "$root/tree/System/Volumes/Data" "$root/tree/Users" "$root/tree/other" || exit 1
printf 'x\n' > "$root/data/Users/alice/Desktop/secret.txt" || exit 1
printf 'y\n' > "$root/tree/other/ok.txt" || exit 1
mount --bind "$root/data" "$root/tree/System/Volumes/Data" || exit 1
mount --bind "$root/data/Users" "$root/tree/Users" || exit 1
"{dust}" -P -j -X "$root/tree/Users" "$root/tree"
"#,
        dust = dust.display()
    );

    let output = match std::process::Command::new("unshare")
        .args([
            "--user",
            "--map-root-user",
            "--mount",
            "bash",
            "-c",
            &script,
        ])
        .output()
    {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("skipping: unshare is not available ({err})");
            return;
        }
        Err(err) => panic!("failed to spawn unshare: {err}"),
        Ok(output) => output,
    };
    let stdout = str::from_utf8(&output.stdout).unwrap();
    let stderr = str::from_utf8(&output.stderr).unwrap();
    // Dust JSON starts with '{'. Setup never prints that. A permission
    // failure from unshare or mount (AppArmor / restricted userns) happens
    // before dust runs, so there is nothing to assert.
    let dust_ran = stdout.trim_start().starts_with('{');
    if !output.status.success() && !dust_ran && namespace_setup_denied(stderr) {
        eprintln!("skipping: unshare/mount not permitted: {stderr}");
        return;
    }
    assert!(
        output.status.success(),
        "unshare/dust failed: {stderr}\n{stdout}"
    );
    assert!(
        stdout.contains("ok.txt"),
        "expected the rest of the tree, got {stdout}"
    );
    assert!(
        !stdout.contains("alice") && !stdout.contains("Desktop") && !stdout.contains("secret.txt"),
        "ignored directory was walked through its other path: {stdout}"
    );
}

#[cfg(target_os = "linux")]
fn namespace_setup_denied(stderr: &str) -> bool {
    let err = stderr.to_ascii_lowercase();
    err.contains("operation not permitted") || err.contains("permission denied")
}
