//! A small filesystem of its own for one member's log directory, which the test fills
//! and frees with no right to mount anything on the host:
//!
//! - On macOS, a disk image, which any user attaches.
//! - On Linux, a tmpfs in a user and mount namespace, which one process holds open until
//!   its standard input ends: the member is started inside with `nsenter`, and the test
//!   reaches the files through `/proc/<pid>/root`. A host that gives a user no such
//!   namespace gives a tmpfs through `sudo` without a password, as CI's runner does.
//!
//! A segment file is 128 MiB long and holds only the blocks written to it, so a member
//! starts in far less room than that.

use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::process::{Process, Undo, output};

/// The filesystem's size.
const SIZE_MIB: u32 = 64;

enum Kind {
    Image,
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
    pub fn make(dir: &Path, name: &str) -> Result<Self, String> {
        let mount = dir.join(name);
        std::fs::create_dir_all(&mount).map_err(|error| error.to_string())?;
        if cfg!(target_os = "macos") {
            let image = dir.join(format!("{name}.dmg"));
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
                    .arg(&image),
            )?;
            output(
                Command::new("hdiutil")
                    .args(["attach", "-quiet", "-nobrowse", "-mountpoint"])
                    .arg(&mount)
                    .arg(&image),
            )?;
            let undo = Undo::with(&["hdiutil", "detach", "-force", &mount.to_string_lossy()]);
            return Ok(Self {
                kind: Kind::Image,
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
        output(
            Command::new("sudo")
                .args(["-n", "mount", "-t", "tmpfs", "-o"])
                .arg(format!("size={SIZE_MIB}m,uid={user},mode=700"))
                .arg("tmpfs")
                .arg(&mount),
        )
        .map_err(|error| format!("no user namespace ({refused}) and no mount ({error})"))?;
        let undo = Undo::with(&["sudo", "-n", "umount", "-l", &mount.to_string_lossy()]);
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
                .arg("mount -t tmpfs -o size=\"$1\" tmpfs \"$2\" && echo mounted && exec cat")
                .args(["sh", &format!("{SIZE_MIB}m")])
                .arg(mount)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped()),
        );
        let mut said = String::new();
        let out = holder.child().stdout.take().expect("the holder's output");
        let _ = BufReader::new(out).read_line(&mut said);
        if said.trim() == "mounted" {
            Ok(holder)
        } else {
            Err("a tmpfs was not mounted in the namespace".to_owned())
        }
    }

    /// The log directory, as a process that [`Room::enter`] starts names it.
    pub fn log_dir(&self) -> PathBuf {
        self.mount.join("log")
    }

    /// The command that runs `program` where the filesystem is mounted.
    pub fn enter(&self, program: &str) -> Command {
        match &self.kind {
            Kind::Image | Kind::Sudo => Command::new(program),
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
            Kind::Image | Kind::Sudo => self.mount.clone(),
            Kind::Namespace(holder) => PathBuf::from(format!("/proc/{}/root", holder.id()))
                .join(self.mount.strip_prefix("/").unwrap_or(&self.mount)),
        }
    }

    /// Writes a file until the filesystem takes no more, and returns its length.
    pub fn fill(&self) -> usize {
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
        let undone = match &self.kind {
            Kind::Image => output(Command::new("hdiutil").args(["detach", "-force", &*mount])),
            Kind::Sudo => output(Command::new("sudo").args(["-n", "umount", "-l", &*mount])),
            // The holder's end is the namespace's, and the mount's with it.
            Kind::Namespace(_) => return,
        };
        match undone {
            Ok(_) => {
                if let Some(undo) = self.undo.take() {
                    undo.done();
                }
            }
            Err(error) => eprintln!("cluster_faults: {mount} is still mounted: {error}"),
        }
    }
}
