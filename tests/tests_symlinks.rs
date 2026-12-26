use assert_cmd::{Command, cargo_bin_cmd};
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command as StdCommand, Stdio};
use std::str;
use std::thread;
use std::time::{Duration, Instant};

use tempfile::Builder;
use tempfile::TempDir;

// File sizes differ on both platform and on the format of the disk.
// Windows: `ln` is not usually an available command; creation of symbolic links requires special enhanced permissions

fn build_temp_file(dir: &TempDir) -> PathBuf {
    let file_path = dir.path().join("notes.txt");
    let mut file = File::create(&file_path).unwrap();
    writeln!(file, "I am a temp file").unwrap();
    file_path
}

fn link_it(link_path: PathBuf, file_path_s: &str, is_soft: bool) -> String {
    let link_name_s = link_path.to_str().unwrap();
    let mut c = Command::new("ln");
    if is_soft {
        c.arg("-s");
    }
    c.arg(file_path_s);
    c.arg(link_name_s);
    assert!(c.output().is_ok());
    link_name_s.into()
}

fn run_with_timeout(mut command: StdCommand, timeout: Duration) -> std::process::Output {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    let started = Instant::now();

    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if started.elapsed() >= timeout {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("dust command timed out after {timeout:?}");
        }
        thread::sleep(Duration::from_millis(10));
    }

    child.wait_with_output().unwrap()
}

#[cfg_attr(target_os = "windows", ignore)]
#[test]
pub fn test_soft_sym_link() {
    let dir = Builder::new().tempdir().unwrap();
    let file = build_temp_file(&dir);
    let dir_s = dir.path().to_str().unwrap();
    let file_path_s = file.to_str().unwrap();

    let link_name = dir.path().join("the_link");
    let link_name_s = link_it(link_name, file_path_s, true);

    let c = format!(" ├── {}", link_name_s);
    let b = format!(" ┌── {}", file_path_s);
    let a = format!("─┴ {}", dir_s);

    let mut cmd = cargo_bin_cmd!("dust");
    // Mac test runners create long filenames in tmp directories
    let output = cmd
        .args(["-p", "-c", "-s", "-w", "999", dir_s])
        .unwrap()
        .stdout;

    let output = str::from_utf8(&output).unwrap();

    assert!(output.contains(a.as_str()));
    assert!(output.contains(b.as_str()));
    assert!(output.contains(c.as_str()));
}

#[cfg_attr(target_os = "windows", ignore)]
#[test]
pub fn test_hard_sym_link() {
    let dir = Builder::new().tempdir().unwrap();
    let file = build_temp_file(&dir);
    let dir_s = dir.path().to_str().unwrap();
    let file_path_s = file.to_str().unwrap();

    let link_name = dir.path().join("the_link");
    link_it(link_name, file_path_s, false);

    let file_output = format!(" ┌── {}", file_path_s);
    let dirs_output = format!("─┴ {}", dir_s);

    let mut cmd = cargo_bin_cmd!("dust");
    // Mac test runners create long filenames in tmp directories
    let output = cmd.args(["-p", "-c", "-w", "999", dir_s]).unwrap().stdout;

    // The link should not appear in the output because multiple inodes are now ordered
    // then filtered.
    let output = str::from_utf8(&output).unwrap();
    assert!(output.contains(dirs_output.as_str()));
    assert!(output.contains(file_output.as_str()));
}

#[cfg_attr(target_os = "windows", ignore)]
#[test]
pub fn test_hard_sym_link_no_dup_multi_arg() {
    let dir = Builder::new().tempdir().unwrap();
    let dir_link = Builder::new().tempdir().unwrap();
    let file = build_temp_file(&dir);
    let dir_s = dir.path().to_str().unwrap();
    let dir_link_s = dir_link.path().to_str().unwrap();
    let file_path_s = file.to_str().unwrap();

    let link_name = dir_link.path().join("the_link");
    let link_name_s = link_it(link_name, file_path_s, false);

    let mut cmd = cargo_bin_cmd!("dust");

    // Mac test runners create long filenames in tmp directories
    let output = cmd
        .args(["-p", "-c", "-w", "999", "-b", dir_link_s, dir_s])
        .unwrap()
        .stdout;

    // The link or the file should appear but not both
    let output = str::from_utf8(&output).unwrap();
    let has_file_only = output.contains(file_path_s) && !output.contains(&link_name_s);
    let has_link_only = !output.contains(file_path_s) && output.contains(&link_name_s);
    assert!(has_file_only || has_link_only);
}

// Regression: dust passed a symlink-to-dir as its root path (no `-L`)
// must walk into the target dir, matching `du`'s `Path::is_dir()`-style
// behavior.
#[cfg_attr(target_os = "windows", ignore)]
#[test]
pub fn test_root_symlink_to_dir_no_follow() {
    let dir = Builder::new().tempdir().unwrap();
    let target = dir.path().join("target");
    std::fs::create_dir(&target).unwrap();
    let mut f = File::create(target.join("notes.txt")).unwrap();
    writeln!(f, "hello").unwrap();

    let link = dir.path().join("link");
    let link_s = link_it(link.clone(), target.to_str().unwrap(), true);

    let mut cmd = cargo_bin_cmd!("dust");
    let output = cmd.args(["-p", "-c", "-w", "999", &link_s]).unwrap().stdout;
    let output = str::from_utf8(&output).unwrap();
    let notes_line = format!("── {}/notes.txt", link_s);
    assert!(
        output.contains(&notes_line),
        "expected `{}` in output, got:\n{}",
        notes_line,
        output
    );
}

#[cfg_attr(target_os = "windows", ignore)]
#[test]
pub fn test_recursive_sym_link() {
    let dir = Builder::new().tempdir().unwrap();
    let dir_s = dir.path().to_str().unwrap();

    let link_name = dir.path().join("the_link");
    let link_name_s = link_it(link_name, dir_s, true);

    let a = format!("─┬ {}", dir_s);
    let b = format!(" └── {}", link_name_s);

    let mut cmd = cargo_bin_cmd!("dust");
    let output = cmd
        .arg("-p")
        .arg("-c")
        .arg("-r")
        .arg("-s")
        .arg("-w")
        .arg("999")
        .arg(dir_s)
        .unwrap()
        .stdout;
    let output = str::from_utf8(&output).unwrap();

    assert!(output.contains(a.as_str()));
    assert!(output.contains(b.as_str()));
}

#[cfg_attr(target_os = "windows", ignore)]
#[test]
pub fn test_recursive_sym_link_with_dereference_skips_repeated_directory() {
    let dir = Builder::new().tempdir().unwrap();
    let dir_s = dir.path().to_str().unwrap();
    let file = build_temp_file(&dir);
    assert!(file.exists());

    let link_name = dir.path().join("loop");
    link_it(link_name.clone(), dir_s, true);

    let mut cmd = StdCommand::new(assert_cmd::cargo::cargo_bin("dust"));
    cmd.env("USERPROFILE", dir.path())
        .env("XDG_CONFIG_HOME", dir.path())
        .args(["-L", "-p", "-c", "-w", "999", dir_s]);
    let output = run_with_timeout(cmd, Duration::from_secs(10));
    let output = str::from_utf8(&output.stdout).unwrap();

    assert_eq!(
        output.matches("notes.txt").count(),
        1,
        "expected the loop target to be visited once, got:\n{}",
        output
    );
    assert!(
        !output.contains(&format!("{}/loop", dir_s)),
        "expected the repeated directory to be skipped, got:\n{}",
        output
    );
}

#[cfg(windows)]
#[test]
pub fn test_recursive_junction_with_dereference_skips_repeated_directory() {
    let dir = Builder::new().tempdir().unwrap();
    let dir_s = dir.path().to_str().unwrap();
    let file = build_temp_file(&dir);
    assert!(file.exists());

    let link_name = dir.path().join("loop");
    let junction = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&link_name)
        .arg(dir_s)
        .output();
    match junction {
        Ok(output) if output.status.success() => {}
        Ok(output) => {
            eprintln!(
                "skipping junction test: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        Err(error) => {
            eprintln!("skipping junction test: {error}");
            return;
        }
    }

    let mut cmd = StdCommand::new(assert_cmd::cargo::cargo_bin("dust"));
    cmd.env("USERPROFILE", dir.path())
        .env("XDG_CONFIG_HOME", dir.path())
        .args(["-L", "-p", "-c", "-w", "999", dir_s]);
    let output = run_with_timeout(cmd, Duration::from_secs(10));
    let output = str::from_utf8(&output.stdout).unwrap();

    assert_eq!(
        output.matches("notes.txt").count(),
        1,
        "expected the loop target to be visited once, got:\n{}",
        output
    );
    let loop_path = link_name.to_str().unwrap();
    assert!(
        !output.contains(loop_path),
        "expected the repeated directory to be skipped, got:\n{}",
        output
    );
}
