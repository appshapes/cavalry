//! Which log directory the driver of a counters file records into, for a command that reads
//! that directory (`spec/durable-log.md`, "The driver"; ADR 0234).
//!
//! A command that turns an instant into a position reads a time index, and the position
//! then goes to the running driver. Read in another driver's directory, where a recording
//! of the same id is another one, the position is a wrong one that the driver can take, and
//! a cut or a purge at it removes what was to stay. So the directory is the one the driver
//! says, in its `log.directory` counter, or one named that proves to be the same. Where
//! neither can be known the command refuses. It never guesses.

use std::path::{Path, PathBuf};

use cavalry_log::dir::CatalogIdentity;
use cavalry_proto::is_typed_as_printed;
use cavalry_shm::counters::CountersReader;
use cavalry_shm::counters::generated::LOG_DIRECTORY;

/// Where the refusals are explained.
pub(crate) const DOC: &str =
    cavalry_proto::doc_url!("how-to/record-a-stream", "when-it-does-not-work");

/// Where starting a driver again, on the two directories that it had, is explained.
pub const DOC_START_AGAIN: &str =
    cavalry_proto::doc_url!("how-to/run-the-driver", "start-a-driver-again");

/// What a refusal of another directory adds: the id may have been read there, as from a
/// finding of `cavalry doctor`, and the same id is another recording in the driver's.
const ANOTHER_RECORDING: &str = "A recording id or a position that you read in the other \
     directory names another recording in the driver's own: look the recording up first with \
     `cavalry doctor`";

/// What the driver says of its log directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriverLog {
    /// The directory's absolute path on the driver's host, `None` where it is too long
    /// for the counter's label or not UTF-8.
    pub path: Option<PathBuf>,
    /// The catalog the driver holds.
    pub catalog: CatalogIdentity,
}

impl DriverLog {
    /// What the driver of `counters` says, `None` for one from before the counter.
    pub fn read(counters: &CountersReader) -> Option<Self> {
        (0..counters.capacity()).find_map(|id| {
            let record = counters.record(id).ok().flatten()?;
            if record.type_id() != LOG_DIRECTORY.0 {
                return None;
            }
            Some(Self {
                path: record
                    .label()
                    .split_once(' ')
                    .map(|(_, path)| PathBuf::from(path)),
                catalog: CatalogIdentity::from_key(record.key())?,
            })
        })
    }

    /// Whether `dir`, as this process sees it, is the driver's log directory.
    pub fn is(&self, dir: &Path) -> bool {
        CatalogIdentity::of(dir).is_ok_and(|found| found == self.catalog)
    }

    /// The path the driver says, where it leads to the driver's catalog from here.
    pub fn found(&self) -> Option<&Path> {
        self.path.as_deref().filter(|path| self.is(path))
    }
}

/// `cavalry run` for the driver directory `dir`, as a message prints it where a driver is to
/// be started. It names both directories, also where they are the defaults. Without them the
/// command starts a driver on the directories of the shell it is typed in, and in a shell
/// that names a cluster member it starts that member on another log directory, an empty one
/// (work item 941). `counters` is the file that the last driver there left: it says the log
/// directory, which is printed where it still leads to that driver's catalog and a shell reads
/// the path as it stands ([`is_typed_as_printed`]). Everywhere else its place says
/// what goes there, which no shell runs as printed.
pub fn run_again(dir: &Path, counters: Option<&CountersReader>) -> String {
    let printable = |path: &Path| {
        let path = std::path::absolute(path).ok()?;
        path.to_str()
            .filter(|path| is_typed_as_printed(path))
            .map(str::to_string)
    };
    let driver = printable(dir).unwrap_or_else(|| "<the driver directory>".to_string());
    let said = counters.and_then(DriverLog::read);
    let log = said.as_ref().and_then(DriverLog::found);
    match log.and_then(printable) {
        Some(log) => format!("`cavalry run --dir {driver} --log-dir {log}`"),
        None => format!(
            "`cavalry run --dir {driver} --log-dir <its log directory>`, with the log directory \
             that the driver had: never start a cluster member on another one, and leave \
             --log-dir out only where no driver ran before"
        ),
    }
}

/// The log directory a command reads for the driver of `counters`: `named`, by
/// `--log-dir` or `CAVALRY_LOG_DIR`, when it is the driver's, and the one the driver says
/// when none is named. The error is the message to print, with what to do next.
pub fn log_dir_of_driver(
    counters: &CountersReader,
    named: Option<&Path>,
) -> Result<PathBuf, String> {
    let Some(driver) = DriverLog::read(counters) else {
        return Err(format!(
            "the driver does not say which log directory it records into, as one that is still \
             starting does not yet and one from before this command never does, so no directory \
             is read and nothing was sent: give the command again, and when this comes again \
             use the `cavalry` command of the driver's own version, or start the driver with \
             this version; see {DOC}"
        ));
    };
    match (named, &driver.path) {
        (Some(named), _) if driver.is(named) => Ok(named.to_path_buf()),
        (Some(named), Some(path)) => Err(format!(
            "{} is not the log directory the driver records into, which is {}, so nothing was \
             sent: leave out --log-dir, and unset CAVALRY_LOG_DIR, and the command reads the \
             driver's own. {ANOTHER_RECORDING} and no --log-dir; see {DOC}",
            named.display(),
            path.display()
        )),
        (Some(named), None) => Err(format!(
            "{} is not the log directory the driver records into, so nothing was sent: name \
             with --log-dir the one that `cavalry run` was started with on this host. \
             {ANOTHER_RECORDING} and that --log-dir; see {DOC}",
            named.display()
        )),
        (None, Some(path)) if driver.is(path) => Ok(path.clone()),
        (None, Some(path)) => Err(format!(
            "the driver records into {}, and that path does not lead to the driver's catalog \
             from here, as in another container or after the directory was moved, so nothing \
             was sent: run the command where the driver runs, or name the directory by its \
             path here with --log-dir; see {DOC}",
            path.display()
        )),
        (None, None) => Err(format!(
            "the path of the driver's log directory is too long for the driver to say, over \
             110 bytes, or is not UTF-8, so nothing was sent: name the directory with \
             --log-dir; see {DOC}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cavalry_shm::counters::CountersFile;

    /// A driver from before the counter, as an upgrade leaves one running beside a newer
    /// command: refused with a directory named and with none, and no default is read.
    #[test]
    fn a_driver_that_does_not_say_its_directory_is_refused() {
        let dir = std::env::temp_dir().join(format!("cavalry-driver-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a directory");
        let file = CountersFile::create(&dir, 1024).expect("a counters file");
        let counters = CountersReader::open(&dir).expect("the counters file opens");
        assert_eq!(DriverLog::read(&counters), None);
        for named in [None, Some(dir.as_path())] {
            let refusal = log_dir_of_driver(&counters, named).expect_err("refused");
            assert!(
                refusal.contains("start the driver with this version") && refusal.contains(DOC),
                "{refusal}"
            );
        }
        drop(file);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The command that starts a driver again names the two directories of the driver that
    /// closed. Where the log directory is gone, its path is over what the counter's label
    /// holds, or a shell would end the path at an `&`, the command has a place for it that no
    /// shell runs, and never a path that is cut or that leads to another log.
    #[test]
    fn a_start_again_names_the_log_directory_whole_or_leaves_its_place() {
        let base = std::env::temp_dir().join(format!("cavalry-run-again-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        // The longest path that the driver says, and one byte more.
        let most = base.join("m");
        let most = base.join("m".repeat(1 + 110 - most.as_os_str().len()));
        let over = PathBuf::from(format!("{}m", most.display()));
        assert_eq!((most.as_os_str().len(), over.as_os_str().len()), (110, 111));
        let ended = base.join("a&b");
        for (log, said) in [(&most, true), (&over, false), (&ended, false)] {
            let dir = base.join("driver");
            cavalry_driver::Driver::start(&dir, log)
                .expect("the driver starts")
                .close()
                .expect("the driver closes");
            let counters = CountersReader::open(&dir).expect("the counters file opens");
            let unknown = format!(
                "`cavalry run --dir {} --log-dir <its log directory>`, with the log directory \
                 that the driver had: never start a cluster member on another one",
                dir.display()
            );
            let command = run_again(&dir, Some(&counters));
            if said {
                assert_eq!(
                    command,
                    format!(
                        "`cavalry run --dir {} --log-dir {}`",
                        dir.display(),
                        log.display()
                    )
                );
                // The directory was moved: a start at the old path would make an empty log.
                std::fs::rename(log, base.join("moved")).expect("the log is moved");
                let moved = run_again(&dir, Some(&counters));
                assert!(moved.starts_with(&unknown), "{moved}");
            } else {
                assert!(command.starts_with(&unknown), "{command}");
            }
            assert!(run_again(&dir, None).starts_with(&unknown));
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}
