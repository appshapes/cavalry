//! The clock of one member's host, stepped: `clock-step.c`, built once by the C
//! compiler that Rust links with, and one file for each member that says by how much.

use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::process::output;

const SOURCE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/faults/clock-step.c");

/// The clock that one member's process and the service beside it read.
pub struct Clock {
    library: PathBuf,
    step: PathBuf,
}

impl Clock {
    /// Builds the library into `dir`, for the clocks of `members` members, each with no
    /// step yet.
    pub fn build(dir: &Path, members: usize) -> Vec<Self> {
        let library = dir.join("clock-step.so");
        let mut compile = Command::new("cc");
        compile
            .arg(if cfg!(target_os = "macos") {
                "-dynamiclib"
            } else {
                "-shared"
            })
            .args(["-fPIC", "-O2", "-Wall", "-Wextra", "-Werror", "-o"])
            .arg(&library)
            .arg(SOURCE)
            .arg("-ldl");
        output(&mut compile).expect("cc builds the clock-step library");
        (0..members)
            .map(|member| {
                let step = dir.join(format!("clock-step-{member}"));
                std::fs::write(&step, 0i64.to_ne_bytes()).expect("the clock's step is written");
                Self {
                    library: library.clone(),
                    step,
                }
            })
            .collect()
    }

    /// Has `command`'s process read this clock.
    pub fn give(&self, command: &mut Command) {
        let preload = if cfg!(target_os = "macos") {
            "DYLD_INSERT_LIBRARIES"
        } else {
            "LD_PRELOAD"
        };
        command
            .env(preload, &self.library)
            .env("CAVALRY_TEST_CLOCK_STEP", &self.step);
    }

    /// Sets the clock `seconds` from the host's, ahead of it or behind.
    pub fn set(&self, seconds: i64) {
        std::fs::OpenOptions::new()
            .write(true)
            .open(&self.step)
            .and_then(|file| file.write_all_at(&seconds.to_ne_bytes(), 0))
            .expect("the clock's step is written");
    }
}
