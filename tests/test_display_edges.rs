use serde_json::Value;
use std::path::Path;
use std::process::Command;
use unicode_width::UnicodeWidthStr;

fn dust_command(isolated_home: &Path) -> Command {
    let mut command = Command::new(assert_cmd::cargo::cargo_bin!("dust"));
    command
        .args(["-P", "-c", "-T", "1"])
        .env("USERPROFILE", isolated_home)
        .env("HOME", isolated_home)
        .env("XDG_CONFIG_HOME", isolated_home.join("config"))
        .env("NO_COLOR", "1");
    command
}

#[test]
fn narrow_terminal_widths_do_not_panic() {
    let isolated_home = tempfile::tempdir().unwrap();
    let tree = isolated_home.path().join("tree");
    let unicode_directory = tree.join("非常に長いディレクトリ名です");
    std::fs::create_dir_all(&unicode_directory).unwrap();
    std::fs::write(unicode_directory.join("file.txt"), b"contents").unwrap();

    for width in 0..=9 {
        let output = dust_command(isolated_home.path())
            .arg("--terminal-width")
            .arg(width.to_string())
            .arg("--skip-total")
            .arg(&tree)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "width {width} failed: {stderr}");
        assert!(stderr.is_empty(), "width {width} wrote to stderr: {stderr}");

        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            !stdout.contains(['█', '▓', '▒', '░', '%']),
            "width {width} kept percent bars: {stdout:?}"
        );
        for line in stdout.lines() {
            assert!(
                UnicodeWidthStr::width(line) <= width,
                "width {width} produced an oversized line: {line:?}"
            );
        }
        if width > 0 {
            assert!(
                stdout.chars().any(|character| !character.is_whitespace()),
                "width {width} produced no readable output: {stdout:?}"
            );
        }
    }
}

#[test]
fn only_file_excludes_empty_directories() {
    let isolated_home = tempfile::tempdir().unwrap();
    let tree = isolated_home.path().join("tree");
    std::fs::create_dir_all(tree.join("empty-directory")).unwrap();
    std::fs::write(tree.join("kept-file.txt"), b"contents").unwrap();

    for flag in ["-F", "--only-file"] {
        let output = dust_command(isolated_home.path())
            .args([flag, "-j"])
            .arg(&tree)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{flag} failed: {stderr}");
        assert!(stderr.is_empty(), "{flag} wrote to stderr: {stderr}");

        let json: Value = serde_json::from_slice(&output.stdout).unwrap();
        let names: Vec<&str> = json["children"]
            .as_array()
            .unwrap()
            .iter()
            .map(|node| node["name"].as_str().unwrap())
            .collect();
        assert!(
            names.iter().any(|name| name.ends_with("kept-file.txt")),
            "{flag} omitted a real file: {names:?}"
        );
        assert!(
            names.iter().all(|name| !name.ends_with("empty-directory")),
            "{flag} included an empty directory: {names:?}"
        );
    }
}
