//! A small filesystem of its own for one member's log directory, which the test fills
//! and frees with no right to mount anything on the host:
//!
//! - On macOS, a disk image, which any user attaches.
//! - On Linux, a tmpfs in a user and mount namespace, which one process holds open until
//!   its standard input ends: the member is started inside with `nsenter`, and the test
//!   reaches the files through `/proc/<pid>/root`. A host that gives a user no such
//!   namespace gives a tmpfs through `sudo` without a password, as CI's runner does.
//!
//! The host's own disk is never filled: the filler is written only where the filesystem
//! is another than the test's directory, and never past the small one's size. A
//! filesystem that cannot be unmounted fails the run (see [`left`]).
//!
//! A segment file is 128 MiB long and holds only the blocks written to it, so a member
//! starts in far less room than that.

use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::image;
use super::process::{DETACH, Process, Undo, lock, output};

/// The page for a Linux host that refuses a user the namespace.
const ON_A_HOST: &str = "docs/how-to/read-the-nightly-run-of-the-heavy-tests.md\
                         #give-the-two-no-room-tests-their-small-disk";

/// The filesystem's size.
const SIZE_MIB: u32 = 64;

/// The mounts that could not be undone.
static LEFT: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// The mounts below `dir` that could not be undone, which nobody may delete through.
pub fn left(dir: &Path) -> Vec<PathBuf> {
    let left = lock(&LEFT);
    left.iter()
        .filter(|mount| mount.starts_with(dir))
        .cloned()
        .collect()
}

/// Whether another filesystem is mounted on a directory in `dir`, a test's directory:
/// taken for one when it cannot be told.
pub fn mounted_in(dir: &Path) -> bool {
    let look = || -> std::io::Result<bool> {
        let device = std::fs::symlink_metadata(dir)?.dev();
        for entry in dir.read_dir()? {
            if std::fs::symlink_metadata(entry?.path())?.dev() != device {
                return Ok(true);
            }
        }
        Ok(false)
    };
    look().unwrap_or(true)
}

enum Kind {
    Image {
        file: PathBuf,
        /// What its attach returned, and all that is detached.
        device: String,
    },
    Namespace(Process),
    Sudo,
}

pub struct Room {
    kind: Kind,
    /// Where the filesystem is mounted, as the member sees it.
    mount: PathBuf,
    undo: Option<Undo>,
}

impl Room {
    /// Makes a filesystem and mounts it at `dir`/`name`, or says why this host cannot.
    /// `dir` is the test's own directory, with no link in its path.
    pub fn make(dir: &Path, name: &str) -> Result<Self, String> {
        let mount = dir.join(name);
        std::fs::create_dir(&mount).map_err(|error| error.to_string())?;
        let room = Self::mounted(dir, name, mount)?;
        room.is_its_own();
        Ok(room)
    }

    /// Fails the test unless what this process reaches is another filesystem than the
    /// test's directory.
    fn is_its_own(&self) {
        let device = |path: &Path| std::fs::metadata(path).expect("the filesystem").dev();
        let beside = self.mount.parent().expect("the test's directory");
        assert!(
            device(&self.here()) != device(beside),
            "{} is not a filesystem of its own, and is not filled",
            self.here().display()
        );
    }

    fn mounted(dir: &Path, name: &str, mount: PathBuf) -> Result<Self, String> {
        if cfg!(target_os = "macos") {
            let file = dir.join(format!("{name}.dmg"));
            output(
                Command::new("hdiutil")
                    .args([
                        "create",
                        "-quiet",
                        "-fs",
                        "APFS",
                        "-volname",
                        "cavalry-faults",
                    ])
                    .args(["-size", &format!("{SIZE_MIB}m")])
                    .arg(&file),
            )?;
            let undo = Undo::with(&[DETACH, &file.to_string_lossy()]);
            let device = image::attach(&file, &mount)?;
            return Ok(Self {
                kind: Kind::Image { file, device },
                mount,
                undo: Some(undo),
            });
        }
        let refused = match Self::namespace(&mount) {
            Ok(holder) => {
                return Ok(Self {
                    kind: Kind::Namespace(holder),
                    mount,
                    undo: None,
                });
            }
            Err(refused) => refused,
        };
        let user = output(Command::new("id").arg("-u"))?;
        let undo = Undo::with(&["sudo", "-n", "umount", "-l", &mount.to_string_lossy()]);
        output(
            Command::new("sudo")
                .args(["-n", "mount", "-t", "tmpfs", "-o"])
                .arg(format!("size={SIZE_MIB}m,uid={user},mode=700,nosuid,nodev"))
                .arg("tmpfs")
                .arg(&mount),
        )
        .map_err(|error| {
            format!("no user namespace ({refused}) and no mount ({error}): see {ON_A_HOST}")
        })?;
        Ok(Self {
            kind: Kind::Sudo,
            mount,
            undo: Some(undo),
        })
    }

    /// A process that holds a namespace in which a tmpfs is mounted at `mount`.
    fn namespace(mount: &Path) -> Result<Process, String> {
        // Asked first, so that a host without them says why.
        output(Command::new("unshare").args(["--user", "--map-root-user", "--mount", "true"]))?;
        let mut holder = Process::start(
            Command::new("unshare")
                .args(["--user", "--map-root-user", "--mount", "sh", "-c"])
                .arg("mount -t tmpfs -o size=\"$1\",nosuid,nodev tmpfs \"$2\" && echo mounted && exec cat")
                .args(["sh", &format!("{SIZE_MIB}m")])
                .arg(mount)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped()),
        );
        let out = holder.child().stdout.take().expect("the holder's output");
        let (tell, told) = std::sync::mpsc::channel();
        // Ends with its line, or with the holder's output.
        std::thread::spawn(move || {
            let mut said = String::new();
            let _ = BufReader::new(out).read_line(&mut said);
            let _ = tell.send(said);
        });
        // A holder that is dropped is killed.
        match told.recv_timeout(Duration::from_secs(60)) {
            Ok(said) if said.trim() == "mounted" => Ok(holder),
            Ok(_) => Err("a tmpfs was not mounted in the namespace".to_owned()),
            Err(_) => Err("no tmpfs was mounted in the namespace within 60 s".to_owned()),
        }
    }

    /// The log directory, as a process that [`Room::enter`] starts names it.
    pub fn log_dir(&self) -> PathBuf {
        self.mount.join("log")
    }

    /// The command that runs `program` where the filesystem is mounted.
    pub fn enter(&self, program: &str) -> Command {
        match &self.kind {
            Kind::Image { .. } | Kind::Sudo => Command::new(program),
            Kind::Namespace(holder) => {
                let mut command = Command::new("nsenter");
                command
                    .args(["--preserve-credentials", "--user", "--mount", "--target"])
                    .arg(holder.id().to_string())
                    .arg(program);
                command
            }
        }
    }

    /// The filesystem, as this process reaches it.
    fn here(&self) -> PathBuf {
        match &self.kind {
            Kind::Image { .. } | Kind::Sudo => self.mount.clone(),
            Kind::Namespace(holder) => PathBuf::from(format!("/proc/{}/root", holder.id()))
                .join(self.mount.strip_prefix("/").unwrap_or(&self.mount)),
        }
    }

    /// Writes a file until the filesystem takes no more, and returns its length.
    pub fn fill(&self) -> usize {
        self.is_its_own();
        let most = (SIZE_MIB as usize) << 20;
        let mut file = std::fs::File::create(self.here().join("filler")).expect("the filler");
        let mut length = 0;
        for block in [1 << 20, 4096, 512] {
            let bytes = vec![0xA5u8; block];
            loop {
                match file.write(&bytes) {
                    Ok(written) => length += written,
                    Err(error) if error.kind() == ErrorKind::StorageFull => break,
                    Err(error) => panic!("the filler: {error}"),
                }
                if length > most {
                    drop(file);
                    let _ = std::fs::remove_file(self.here().join("filler"));
                    panic!("{length} bytes went into a filesystem of {most}");
                }
            }
        }
        length
    }

    /// Removes the filler, and waits until the filesystem gives the room again.
    pub fn free(&self) {
        std::fs::remove_file(self.here().join("filler")).expect("the filler is removed");
        let probe = self.here().join("probe");
        let deadline = Instant::now() + Duration::from_secs(30);
        while let Err(error) = std::fs::write(&probe, vec![0u8; 8 << 20]) {
            assert!(
                Instant::now() < deadline,
                "no room 30 s after the filler: {error}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        std::fs::remove_file(&probe).expect("the probe is removed");
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        let mount = self.mount.to_string_lossy();
        let undo = || match &self.kind {
            Kind::Image { file, device } => {
                image::detach(file, Some(device)).map(|()| String::new())
            }
            Kind::Sudo => output(Command::new("sudo").args(["-n", "umount", "-l", &*mount])),
            // The holder's end is the namespace's, and the mount's with it.
            Kind::Namespace(_) => Ok(String::new()),
        };
        let undone = undo().or_else(|_| {
            std::thread::sleep(Duration::from_secs(1));
            undo()
        });
        match undone {
            Ok(_) => {
                if let Some(undo) = self.undo.take() {
                    undo.done();
                }
            }
            Err(error) => {
                eprintln!("cluster_faults: {mount} is still mounted: {error}");
                lock(&LEFT).push(self.mount.clone());
            }
        }
    }
}
