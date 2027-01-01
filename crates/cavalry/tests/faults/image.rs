//! A disk image that a test attaches on macOS, and how it is detached again.
//!
//! A developer's Mac has other images attached, another program's or another run's, and
//! a detach takes a device, a name such as `/dev/disk4` that macOS gives to the next
//! image once it is free. So a device is never detached on its name alone. Each time,
//! `hdiutil info`, the system's own list, is asked which device the image *file* is on.
//! The file is the test's: it is in the test's directory, which the test made under a
//! name that was not there and which nobody else can write to. A test also holds the
//! device that its attach returned, and detaches no other.
//!
//! The detach is a plain one, which the system refuses while a process has a file open
//! on the image. The test's processes are killed first, so it is asked again until they
//! are gone. Force comes after [`PLAINLY`], on that same device, and the run says so.
//! An image counts as detached when the system's list no longer has it.
//!
//! When the program and its keeper are killed at one moment, its images stay attached.
//! The next run finds them ([`of_earlier_runs`]) and detaches them, never with force.

use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use super::disk::whose;
use super::process::{output, runs};

/// For how long an image is detached without force before force is used.
const PLAINLY: Duration = Duration::from_secs(10);

/// For how long an image is detached at all.
const AT_ALL: Duration = Duration::from_secs(20);

/// Each image in what `hdiutil info` prints, with its whole device, the one that has the
/// image's partition table, or the first that is listed where none has: empty where
/// there is none. An image has a second whole device, which macOS makes for its volumes.
fn listed(said: &str) -> Vec<(&str, &str)> {
    let mut images: Vec<(&str, &str)> = Vec::new();
    for line in said.lines() {
        if let Some(rest) = line.strip_prefix("image-path") {
            let file = rest.trim_start().strip_prefix(": ").unwrap_or_default();
            images.push((file, ""));
        } else if line.starts_with("/dev/")
            && let Some((_, device)) = images.last_mut()
        {
            let mut words = line.split_whitespace();
            let name = words.next().unwrap_or_default();
            if device.is_empty() || words.next() == Some("GUID_partition_scheme") {
                *device = name;
            }
        }
    }
    images
}

fn info() -> Result<String, String> {
    output(Command::new("hdiutil").arg("info"))
}

/// The device that the image `file` is on, or `None` when it is not attached.
fn device_of(file: &Path) -> Result<Option<String>, String> {
    let said = info()?;
    let found = listed(&said)
        .into_iter()
        .find(|(image, _)| Path::new(image) == file);
    Ok(found.map(|(_, device)| device.to_owned()))
}

/// Whether `device` has a line of its own in what `hdiutil attach` prints. It prints the
/// image's devices in the order of their names as text, so that `/dev/disk10` stands
/// before `/dev/disk9`: the first line does not say which is the image's.
fn names(said: &str, device: &str) -> bool {
    said.lines()
        .any(|line| line.split_whitespace().next() == Some(device))
}

/// Attaches the image `file` at `mount`, and returns the device it is on: the one that
/// the system's list has for it, which the attach has to have named too.
pub fn attach(file: &Path, mount: &Path) -> Result<String, String> {
    let said = output(
        Command::new("hdiutil")
            .args(["attach", "-nobrowse", "-mountpoint"])
            .arg(mount)
            .arg(file),
    )?;
    match device_of(file) {
        Ok(Some(found)) if names(&said, &found) => Ok(found),
        other => {
            let undone = detach(file, None);
            Err(format!(
                "hdiutil attached {} and printed `{said}`, and its list says {other:?}; \
                 detached again: {undone:?}",
                file.display()
            ))
        }
    }
}

/// Detaches the image `file`, and returns once the system's list no longer has it.
/// `device` is what its attach returned, and another is not detached. The keeper knows
/// none, being told of the file before the attach, and takes the one that is listed.
pub fn detach(file: &Path, device: Option<&str>) -> Result<(), String> {
    gone(file, device, true)
}

fn gone(file: &Path, device: Option<&str>, may_force: bool) -> Result<(), String> {
    let bound = if may_force { AT_ALL } else { PLAINLY };
    let began = Instant::now();
    let mut forced = false;
    let mut refused = String::new();
    while let Some(on) = device_of(file)? {
        if device.is_some_and(|device| device != on) {
            return Err(format!(
                "{} is on `{on}` and was attached on {device:?}: not detached",
                file.display()
            ));
        }
        if began.elapsed() >= bound {
            return Err(format!(
                "{} is still attached on `{on}`: {refused}",
                file.display()
            ));
        }
        let mut command = Command::new("hdiutil");
        command.arg("detach");
        if began.elapsed() >= PLAINLY {
            command.arg("-force");
            if !forced {
                // The keeper's reader may have gone, and that stops nothing here.
                let _ = writeln!(
                    std::io::stderr(),
                    "cluster_faults: {} is detached from {on} WITH FORCE, after {} s \
                     without: {refused}",
                    file.display(),
                    PLAINLY.as_secs()
                );
                forced = true;
            }
        }
        if let Err(why) = output(command.arg(&on)) {
            refused = why;
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    Ok(())
}

/// The images of this run that the system still lists, each with its device: those in a
/// directory that [`super::own_directory`] named for this program.
pub fn still_attached() -> Result<Vec<String>, String> {
    if !cfg!(target_os = "macos") {
        return Ok(Vec::new());
    }
    let ours = format!("/cavalry-faults-{}-", std::process::id());
    Ok(listed(&info()?)
        .into_iter()
        .filter(|(file, _)| file.contains(&ours))
        .map(|(file, device)| format!("{file} on {device}"))
        .collect())
}

/// The images in `said` that an earlier run left: each file is right in a test's
/// directory in `temporary`, and the program that made the directory no longer `runs`.
/// One whose program runs is another run's, and every other image is none of ours.
fn left_in<'a>(said: &'a str, temporary: &Path, runs: impl Fn(u32) -> bool) -> Vec<&'a Path> {
    listed(said)
        .into_iter()
        .map(|(file, _)| Path::new(file))
        .filter(|file| {
            let program = file
                .parent()
                .filter(|dir| dir.parent() == Some(temporary))
                .and_then(|dir| whose(dir.file_name()?.to_str()?));
            program.is_some_and(|(program, _)| !runs(program))
        })
        .collect()
}

/// Detaches, without force, each image that an earlier run left attached, and returns
/// them. One that does not go is an error with its name: a process still holds it, which
/// this run did not start and does not signal.
pub fn of_earlier_runs() -> Result<Vec<String>, String> {
    if !cfg!(target_os = "macos") {
        return Ok(Vec::new());
    }
    let temporary = std::env::temp_dir()
        .canonicalize()
        .map_err(|error| format!("the directory for temporary files: {error}"))?;
    let said = info()?;
    let mut detached = Vec::new();
    let mut stayed = Vec::new();
    for file in left_in(&said, &temporary, runs) {
        match gone(file, None, false) {
            Ok(()) => detached.push(file.display().to_string()),
            Err(why) => stayed.push(why),
        }
    }
    if stayed.is_empty() {
        return Ok(detached);
    }
    Err(format!(
        "an earlier run's disk image does not go without force: {}. `ps axww` shows what \
         still runs in the directory that the image is in: end that alone, by its process \
         id, with `kill -KILL` where `kill` does not do it",
        stayed.join("; ")
    ))
}

/// Shows, before any test, that an image is found by its own file alone, and with the
/// whole device and not a part of it, in a list as `hdiutil info` prints it.
pub fn the_list_is_read() {
    let said = "framework       : 1\n\
                ====\n\
                image-path      : /t/a room-1.dmg\n\
                image-alias     : /t/a room-1.dmg\n\
                /dev/disk4\tGUID_partition_scheme\t\n\
                /dev/disk4s1\tx\t\n\
                /dev/disk5s1\tx\t/t/room-1\n\
                ====\n\
                image-path      : /t/a room-1.dmg.old\n\
                ====\n\
                image-path      : /t/b: c.dmg\n\
                /dev/disk9\tx\t/t/room-1\n\
                ====\n\
                image-path      : /t/d.dmg\n\
                /dev/disk12\tx\t\n\
                /dev/disk11\tGUID_partition_scheme\t\n";
    assert_eq!(
        listed(said),
        [
            ("/t/a room-1.dmg", "/dev/disk4"),
            ("/t/a room-1.dmg.old", ""),
            ("/t/b: c.dmg", "/dev/disk9"),
            ("/t/d.dmg", "/dev/disk11"),
        ],
        "each image with its own device"
    );
    let said = "/dev/disk10\tx\t\n\
                /dev/disk10s1\tx\t/t/room-1\n\
                /dev/disk9\tGUID_partition_scheme\t\n";
    assert!(
        names(said, "/dev/disk9") && !names(said, "/dev/disk1") && !names(said, ""),
        "the attach named the device, wherever it printed it"
    );
    assert!(
        listed("framework       : 1\n").is_empty(),
        "no image is made up"
    );

    // Program 7 has ended and program 8 runs.
    let said = "image-path      : /t/cavalry-faults-7-1-x/room-0.dmg\n\
                image-path      : /t/cavalry-faults-8-1-x/room-0.dmg\n\
                image-path      : /t/cavalry-faults-7-1-x/deeper/room-0.dmg\n\
                image-path      : /u/cavalry-faults-7-1-x/room-0.dmg\n\
                image-path      : /t/somebody/room-0.dmg\n\
                image-path      : /t/room-0.dmg\n";
    assert_eq!(
        left_in(said, Path::new("/t"), |program| program == 8),
        [Path::new("/t/cavalry-faults-7-1-x/room-0.dmg")],
        "an ended run's image, and nobody else's"
    );
}
