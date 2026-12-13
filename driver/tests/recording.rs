use std::fs;
use std::path::Path;
use std::process::Command;

#[test]
fn failed_recording_survives_a_successful_compile_until_that_unit_recovers() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("refs-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let source = dir.join("mini.rs");
    fs::write(&source, "#[test] fn smoke() {}").unwrap();
    let record = dir.join("mini-aaaa.test.json");
    let marker = dir.join("mini-aaaa.test.failed");
    let other = dir.join("mini-bbbb.test.failed");
    fs::write(&other, "other").unwrap();
    let sysroot = Command::new("rustc")
        .args(["--print", "sysroot"])
        .output()
        .unwrap();
    assert!(sysroot.status.success());
    let root = String::from_utf8(sysroot.stdout).unwrap();
    let mut compile = Command::new(env!("CARGO_BIN_EXE_pion-rustc"));
    compile
        .env("PION_REFS_DIR", &dir)
        .env("CARGO_PKG_NAME", "mini-package")
        .arg(
            Path::new(root.trim())
                .join("bin")
                .join(format!("rustc{}", std::env::consts::EXE_SUFFIX)),
        )
        .args([
            "--crate-name",
            "mini",
            "--test",
            "-C",
            "metadata=aaaa",
            "--emit=metadata",
            "--out-dir",
        ])
        .arg(&dir)
        .arg(source);

    // Obstruct the JSON path while keeping the marker directory writable.
    fs::create_dir(&record).unwrap();
    assert!(compile.status().unwrap().success());
    assert_eq!(fs::read_to_string(&marker).unwrap(), "mini-package");
    fs::remove_dir(&record).unwrap();
    assert!(compile.status().unwrap().success());
    assert!(
        fs::read_to_string(&record)
            .unwrap()
            .contains("\"test\":\"smoke\"")
    );
    assert!(!marker.exists());
    assert_eq!(fs::read_to_string(other).unwrap(), "other");
    fs::remove_dir_all(dir).unwrap();
}
