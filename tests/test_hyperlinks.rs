use assert_cmd::cargo_bin_cmd;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

// Hyperlinks are OSC 8 escapes: ESC ]8;;URL ESC \ TEXT ESC ]8;; ESC \
const LINK_START: &str = "\x1B]8;;";
const LINK_END: &str = "\x1B\\";

fn run<T: AsRef<OsStr>>(args: &[T]) -> String {
    let mut cmd = cargo_bin_cmd!("dust");
    // No progress bar, and a fixed width so output does not depend on the terminal
    cmd.args(["-P", "--terminal-width", "200"]);
    cmd.args(args);
    let finished = cmd.unwrap();
    assert_eq!(String::from_utf8_lossy(&finished.stderr), "");
    String::from_utf8(finished.stdout).unwrap()
}

fn file_url(path: &Path) -> String {
    let abs = std::fs::canonicalize(path).unwrap();
    format!("file://{}", abs.display())
}

// The output with every OSC 8 escape removed, keeping the linked text.
fn strip_links(output: &str) -> String {
    let mut out = String::new();
    let mut rest = output;
    while let Some(start) = rest.find(LINK_START) {
        out.push_str(&rest[..start]);
        let after = &rest[start + LINK_START.len()..];
        let end = after.find(LINK_END).expect("unterminated OSC 8 escape");
        rest = &after[end + LINK_END.len()..];
    }
    out.push_str(rest);
    out
}

#[cfg(target_family = "unix")]
#[test]
fn test_always_links_each_name_to_its_path() {
    let output = run(&["--hyperlinks=always", "tests/test_dir/many"]);
    let hello = PathBuf::from("tests/test_dir/many/hello_file");
    let link = format!(
        "{LINK_START}{}{LINK_END}hello_file{LINK_START}{LINK_END}",
        file_url(&hello)
    );
    assert!(output.contains(&link), "{output:?}");
    // The padding after a shorter name is outside the link
    assert!(
        output.contains(&format!("a_file{LINK_START}{LINK_END} ")),
        "{output:?}"
    );
}

#[test]
fn test_bare_flag_means_always() {
    let output = run(&["--hyperlinks", "tests/test_dir/many"]);
    assert!(output.contains(LINK_START), "{output:?}");
}

#[test]
fn test_links_do_not_change_the_layout() {
    let linked = run(&["--hyperlinks=always", "tests/test_dir"]);
    let plain = run(&["--hyperlinks=never", "tests/test_dir"]);
    assert_eq!(strip_links(&linked), plain);
}

#[test]
fn test_auto_is_off_when_piped() {
    // Tests capture stdout, so it is not a terminal.
    let output = run(&["tests/test_dir/many"]);
    assert!(!output.contains(LINK_START), "{output:?}");
}

#[test]
fn test_never_has_no_links() {
    let output = run(&["--hyperlinks=never", "tests/test_dir/many"]);
    assert!(!output.contains(LINK_START), "{output:?}");
}

#[test]
fn test_total_row_is_not_linked() {
    let output = run(&[
        "--hyperlinks=always",
        "tests/test_dir/many",
        "tests/test_dir_unicode",
    ]);
    assert!(output.contains("(total)"), "{output:?}");
    assert!(
        !output.contains(&format!("{LINK_END}(total)")),
        "{output:?}"
    );
}

#[test]
fn test_file_types_are_not_linked() {
    // -t prints a .txt row; a file named .txt in the working directory must
    // not turn it into a link.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("x.txt"), b"x").unwrap();
    std::fs::write(dir.path().join(".txt"), b"x").unwrap();
    let mut cmd = cargo_bin_cmd!("dust");
    cmd.current_dir(dir.path());
    cmd.args(["-P", "--hyperlinks=always", "-t", "."]);
    let output = String::from_utf8(cmd.unwrap().stdout).unwrap();
    assert!(output.contains(".txt"), "{output:?}");
    assert!(!output.contains(LINK_START), "{output:?}");
}

#[cfg(target_family = "unix")]
#[test]
fn test_url_escapes_special_characters() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a b%c"), b"x").unwrap();
    let output = run(&[OsStr::new("--hyperlinks=always"), dir.path().as_os_str()]);
    assert!(output.contains("/a%20b%25c"), "{output:?}");
}

#[test]
fn test_config_file_sets_hyperlinks() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config.toml");
    std::fs::write(&config, "hyperlinks = \"always\"\n").unwrap();
    let output = run(&[
        OsStr::new("--config"),
        config.as_os_str(),
        OsStr::new("tests/test_dir/many"),
    ]);
    assert!(output.contains(LINK_START), "{output:?}");
}
