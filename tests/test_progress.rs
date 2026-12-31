// The progress indicator draws on stderr. When stderr can't be written (a
// full disk here; a pipe whose reader has exited fails the same way), dust
// must still print its results rather than panic.
#[cfg(target_os = "linux")]
#[test]
pub fn test_unwritable_stderr_still_prints_output() {
    use std::fs::OpenOptions;
    use std::process::Command;

    let full = OpenOptions::new().write(true).open("/dev/full").unwrap();
    // No -P: the progress indicator must be running
    let output = Command::new(env!("CARGO_BIN_EXE_dust"))
        .arg("-c")
        .arg("tests/test_dir")
        .stderr(full)
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "dust exited with {}",
        output.status
    );
    let stdout = std::str::from_utf8(&output.stdout).unwrap();
    assert!(stdout.contains("many"), "{stdout}");
}
