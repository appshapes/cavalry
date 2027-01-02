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
use cavalry_shm::counters::CountersReader;
use cavalry_shm::counters::generated::LOG_DIRECTORY;

/// Where the refusals are explained.
pub(crate) const DOC: &str =
    cavalry_proto::doc_url!("how-to/record-a-stream", "when-it-does-not-work");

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
}
