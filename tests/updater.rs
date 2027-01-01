//! Runs deploy/pirack-update against a local "release" with a fake systemctl.

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use tempfile::TempDir;

/// A daemon that "runs" unless its binary contains the word `broken`, and that systemd
/// keeps starting again if it contains `crashing`.
const SYSTEMCTL: &str = r#"#!/bin/sh
echo "$*" >> "$LOG"
if [ "$1" = show ]; then
    if grep -q crashing "$PIRACK_BIN"; then wc -l < "$LOG"; else echo same; fi
    exit
fi
[ -e "$PIRACK_BIN" ] && ! grep -q broken "$PIRACK_BIN"
"#;

struct Pi(TempDir);

impl Pi {
    fn new() -> Self {
        let pi = Self(tempfile::tempdir().unwrap());
        for directory in ["release", "state", "path"] {
            fs::create_dir(pi.path(directory)).unwrap();
        }
        write_executable(&pi.path("path/systemctl"), SYSTEMCTL);
        pi
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn release(&self, content: &str) {
        let asset = self.path("release/pirack-aarch64");
        fs::write(&asset, content).unwrap();
        let sum = Command::new("sha256sum").arg(&asset).output().unwrap();
        fs::write(self.path("release/pirack-aarch64.sha256"), sum.stdout).unwrap();
    }

    fn update(&self) -> Output {
        let path = format!(
            "{}:{}",
            self.path("path").display(),
            std::env::var("PATH").unwrap()
        );
        Command::new(concat!(env!("CARGO_MANIFEST_DIR"), "/deploy/pirack-update"))
            .env("PATH", path)
            .env("LOG", self.path("log"))
            .env(
                "PIRACK_URL",
                format!("file://{}", self.path("release").display()),
            )
            .env("PIRACK_BIN", self.path("pirack"))
            .env("PIRACK_STATE", self.path("state"))
            .env("PIRACK_SETTLE", "0")
            .output()
            .unwrap()
    }

    fn installed(&self) -> String {
        fs::read_to_string(self.path("pirack")).unwrap()
    }

    fn restarts(&self) -> usize {
        fs::read_to_string(self.path("log"))
            .unwrap_or_default()
            .lines()
            .filter(|line| line.starts_with("restart"))
            .count()
    }
}

fn write_executable(path: &Path, content: &str) {
    fs::write(path, content).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn installs_updates_and_then_leaves_it_alone() {
    let pi = Pi::new();
    for version in ["#!/bin/sh\necho v1\n", "#!/bin/sh\necho v2\n"] {
        pi.release(version);
        let output = pi.update();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(pi.installed(), version);
    }
    assert!(pi.update().status.success());
    assert_eq!(
        pi.restarts(),
        2,
        "an unchanged release must not restart the display"
    );
    assert!(!pi.path("pirack.new").exists());
}

#[test]
fn rolls_back_a_broken_release_and_does_not_retry_it() {
    let pi = Pi::new();
    pi.release("good");
    assert!(pi.update().status.success());

    pi.release("broken");
    assert!(!pi.update().status.success());
    assert_eq!(pi.installed(), "good");
    let restarts = pi.restarts();
    assert!(pi.update().status.success());
    assert_eq!(pi.restarts(), restarts);

    pi.release("fixed");
    assert!(pi.update().status.success());
    assert_eq!(pi.installed(), "fixed");
}

#[test]
fn rolls_back_a_release_that_systemd_keeps_restarting() {
    let pi = Pi::new();
    pi.release("good");
    assert!(pi.update().status.success());

    pi.release("crashing");
    assert!(!pi.update().status.success());
    assert_eq!(pi.installed(), "good");
}

#[test]
fn rejects_a_corrupt_download() {
    let pi = Pi::new();
    pi.release("good");
    assert!(pi.update().status.success());
    pi.release("next");
    fs::write(pi.path("release/pirack-aarch64"), "tampered").unwrap();
    assert!(!pi.update().status.success());
    assert_eq!(pi.installed(), "good");
}

#[test]
fn an_unreachable_server_changes_nothing() {
    let pi = Pi::new();
    pi.release("good");
    assert!(pi.update().status.success());
    fs::remove_dir_all(pi.path("release")).unwrap();
    assert!(!pi.update().status.success());
    assert_eq!(pi.installed(), "good");
    assert_eq!(pi.restarts(), 1);
}
