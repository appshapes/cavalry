//! What these tests take of the host's disk, and what they leave on it: each is bounded,
//! and a host's disk is never filled by them.
//!
//! A test's directory holds four drivers' directories, the members' and the client's.
//! On Linux a driver reserves the whole of a log buffer as it makes one, 48 MiB for a
//! term of 16 MiB and 192 MiB for one of 64 MiB, so that a full disk is an error there
//! and no fault of memory later (`cavalry-shm`'s `allocate`). On macOS the same files
//! take what was written to them. One test's directory was 2.6 to 2.85 GiB at its
//! largest on Linux. On a Mac it was 32 to 44 MiB, and 230 with the disk images of a
//! test without room.

use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use super::{own_directory, process, room};

const MIB: u64 = 1 << 10;
const GIB: u64 = 1 << 20;

/// The most, in KiB, that one test's directory holds while the test runs. A test whose
/// directory grows past it fails (`Cluster::weigh`), so the number stays true.
pub const A_TEST_KIB: u64 = 4 * GIB;

/// The most, in KiB, that stays of tests that failed and of programs that were ended:
/// this run's and every earlier one's together.
const KEPT_KIB: u64 = 2 * GIB;

/// What a run leaves free, in KiB, when every test takes its most: the host's own.
const SPARE_KIB: u64 = 5 * GIB;

/// The least room, in KiB, that a run of `at_a_time` tests at once begins with.
fn least_free_kib(at_a_time: usize) -> u64 {
    at_a_time as u64 * A_TEST_KIB + KEPT_KIB + SPARE_KIB
}

/// This run's directories that were kept for a failure.
static FAILED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// The disk's room in KiB that `path` takes, with all that is in it, on the filesystem
/// it is on: what is mounted in it is another's, and a link is not followed. A file that
/// goes meanwhile takes none.
pub fn held_kib(path: &Path) -> u64 {
    fn blocks(path: &Path, device: u64) -> u64 {
        let Ok(found) = std::fs::symlink_metadata(path) else {
            return 0;
        };
        if found.dev() != device {
            return 0;
        }
        let within = match path.read_dir() {
            Ok(entries) if found.is_dir() => entries
                .flatten()
                .map(|entry| blocks(&entry.path(), device))
                .sum(),
            _ => 0,
        };
        found.blocks() + within
    }
    // A block here is 512 bytes, whatever the filesystem's own are.
    std::fs::symlink_metadata(path).map_or(0, |found| blocks(path, found.dev()) / 2)
}

/// Removes the log buffers from a test's directory: most of its room, and nothing that
/// says why a test failed. The members' logs, their counters and what they wrote stay.
fn shed(dir: &Path) {
    let directory = |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|found| found.is_dir());
    for driver in dir.read_dir().into_iter().flatten().flatten() {
        for buffers in ["images", "publications"] {
            let buffers = driver.path().join(buffers);
            if !directory(&driver.path()) || !directory(&buffers) {
                continue;
            }
            for file in buffers.read_dir().into_iter().flatten().flatten() {
                if file.path().extension().is_some_and(|it| it == "logbuffer") {
                    let _ = std::fs::remove_file(file.path());
                }
            }
        }
    }
}

/// How many of `sizes`, the newest first, stay within `bound`.
fn within(sizes: &[u64], bound: u64) -> usize {
    let mut sum = 0;
    sizes
        .iter()
        .take_while(|size| {
            sum += **size;
            sum <= bound
        })
        .count()
}

/// Sheds each of `dirs`, the newest first, and removes those past `bound`. Returns what
/// it removed.
fn bounded(dirs: &[PathBuf], bound: u64) -> Vec<PathBuf> {
    for dir in dirs {
        shed(dir);
    }
    let sizes: Vec<u64> = dirs.iter().map(|dir| held_kib(dir)).collect();
    dirs[within(&sizes, bound)..]
        .iter()
        .filter(|dir| std::fs::remove_dir_all(dir).is_ok())
        .cloned()
        .collect()
}

/// Keeps a test's directory to be read, without its log buffers and within the bound.
pub fn keep(dir: &Path) {
    super::process::lock(&FAILED).push(dir.to_owned());
    for gone in tidy(None) {
        eprintln!("removed, past the bound of what is kept: {gone}");
    }
}

/// The program that made a test's directory of this name, by its process id, and when it
/// made it, or `None` for a directory that is no test's.
pub fn whose(name: &str) -> Option<(u32, u128)> {
    let mut parts = name.strip_prefix("cavalry-faults-")?.splitn(3, '-');
    let program = parts.next()?.parse().ok()?;
    let made = parts.next()?.parse().ok()?;
    parts.next()?;
    Some((program, made))
}

/// Holds what is left of failed tests and of programs that were ended to its bound, the
/// newest staying, and says what it removed. `gone` is a program that is taken for ended
/// though its process id is still there. It passes over a directory whose program runs,
/// but for this run's failed tests, and over one in which a filesystem is mounted, and
/// follows no link.
pub fn tidy(gone: Option<u32>) -> Vec<String> {
    let failed = super::process::lock(&FAILED);
    let Ok(entries) = std::env::temp_dir().read_dir() else {
        return Vec::new();
    };
    let mut old: Vec<(u128, PathBuf)> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| {
            let (program, made) = whose(entry.file_name().to_str()?)?;
            let path = entry.path();
            let ended = failed.iter().any(|dir| dir.file_name() == path.file_name())
                || gone == Some(program)
                || (program != std::process::id() && !process::runs(program));
            (ended && !room::mounted_in(&path)).then_some((made, path))
        })
        .collect();
    old.sort_unstable_by(|a, b| b.cmp(a));
    let old: Vec<PathBuf> = old.into_iter().map(|(_, dir)| dir).collect();
    bounded(&old, KEPT_KIB)
        .iter()
        .map(|dir| dir.display().to_string())
        .collect()
}

/// Refuses a run that would begin on a filesystem in memory, or with less room than its
/// tests can take where they write, the host's directory for temporary files.
pub fn enough_free(at_a_time: usize) -> Result<String, String> {
    let dir = std::env::temp_dir();
    let dir = dir.canonicalize().map_err(|error| {
        format!(
            "{}, the directory for temporary files: {error}",
            dir.display()
        )
    })?;
    if cfg!(target_os = "linux") {
        let kind = process::output(Command::new("stat").args(["-f", "-c", "%T"]).arg(&dir))?;
        on_a_disk(&dir, &kind)?;
    }
    let said = process::output(Command::new("df").env("LC_ALL", "C").arg("-Pk").arg(&dir))?;
    let free = free_kib(&said).ok_or_else(|| format!("df printed `{said}`"))?;
    judge(&dir, free, at_a_time)
}

fn on_a_disk(dir: &Path, kind: &str) -> Result<(), String> {
    if matches!(kind, "tmpfs" | "ramfs") {
        return Err(format!(
            "{} is a {kind}, which is the host's memory: set TMPDIR to a directory on a disk",
            dir.display()
        ));
    }
    Ok(())
}

/// The room in KiB in what `df -Pk` prints of one filesystem: its second line's fourth
/// field.
fn free_kib(said: &str) -> Option<u64> {
    let mut fields = said.lines().nth(1)?.split_whitespace();
    fields.nth(3)?.parse().ok()
}

fn judge(dir: &Path, free: u64, at_a_time: usize) -> Result<String, String> {
    let least = least_free_kib(at_a_time);
    let (free_mib, least_mib) = (free / MIB, least / MIB);
    if free < least {
        return Err(format!(
            "{} has {free_mib} MiB free, and {at_a_time} of these tests at a time begin \
             with {least_mib} MiB or more: free some, set TMPDIR to a directory on another \
             disk, or run fewer at a time with `--test-threads 1`",
            dir.display()
        ));
    }
    Ok(format!(
        "{free_mib} MiB free in {}, at least {least_mib} asked",
        dir.display()
    ))
}

/// Shows, before any test, that each bound here refuses what is past it and passes what
/// is at it, on numbers and on directories made up for it.
pub fn the_bounds_hold() {
    let dir = Path::new("/a b");
    assert_eq!(free_kib("head\nfs 99 1 7 1% /a b\n"), Some(7), "df's room");
    assert_eq!(free_kib("head\n"), None, "no room is made up");
    assert_eq!(whose("cavalry-faults-7-9-a_b"), Some((7, 9)), "a test's");
    for other in ["cavalry-faults-7-a_b", "cavalry-7-9-a_b", "x"] {
        assert_eq!(whose(other), None, "{other} is no test's directory");
    }
    for at_a_time in [1, 4] {
        let least = least_free_kib(at_a_time);
        assert!(judge(dir, least - 1, at_a_time).is_err(), "too little room");
        assert!(judge(dir, least, at_a_time).is_ok(), "just enough room");
    }
    assert!(on_a_disk(dir, "tmpfs").is_err(), "a disk in memory");
    assert!(on_a_disk(dir, "ext2/ext3").is_ok(), "a disk");
    assert_eq!(within(&[2, 3, 1], 5), 2, "what is at the bound stays");
    assert_eq!(
        within(&[2, 4, 1], 5),
        1,
        "and nothing older than what is past it"
    );
    assert_eq!(within(&[6], 5), 0, "one that is past it alone");

    // Three directories of failed tests, the newest first, each with 256 KiB that stay
    // and 1 MiB in a log buffer.
    let own = own_directory("the_bounds");
    let made: Vec<PathBuf> = (0..3).map(|n| own.join(n.to_string())).collect();
    let write = |path: PathBuf, kib: usize| {
        std::fs::create_dir_all(path.parent().expect("a directory")).expect("a directory");
        let mut file = std::fs::File::create(path).expect("a file");
        file.write_all(&vec![1; kib << 10]).expect("its bytes");
        // What a file takes is known once it is on the disk.
        file.sync_all().expect("on the disk");
    };
    for dir in &made {
        write(dir.join("member-0/counters"), 128);
        write(dir.join("member-0-log/0-0.rec"), 128);
        write(dir.join("member-0/publications/1.logbuffer"), 1024);
        assert!(held_kib(dir) >= 1280, "what is in it is weighed");
    }
    let one = {
        shed(&made[0]);
        held_kib(&made[0])
    };
    assert!((256..1024).contains(&one), "the log buffer went: {one} KiB");
    // Room for two and not for three.
    let removed = bounded(&made, 2 * one + one / 2);
    assert_eq!(removed, [made[2].clone()], "the oldest goes");
    assert!(made[1].join("member-0-log/0-0.rec").exists(), "a log stays");
    assert!(held_kib(&own) <= 2 * one + one / 2, "the bound holds");
    std::fs::remove_dir_all(&own).expect("this check's directory goes");
}
