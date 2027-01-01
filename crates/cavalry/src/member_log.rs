//! Which recordings of a cluster member `cavalry record` may cut: of its log none, and of
//! its snapshots none that a start can need (`docs/how-to/run-a-cluster.md`; ADR 0213 and
//! ADR 0215).
//!
//! A member votes by the log it holds. One whose log was cut by command comes back
//! without entries it has acknowledged and can elect a leader that lacks them too, and
//! then entries that the cluster answered to a client are in no member's log (work item
//! 853). The driver cannot tell a member's recordings from another program's, and the
//! member cuts its own log with the same commands. So the refusal is here, in the
//! command an operator types, before anything is sent.
//!
//! A whole recording below the member's snapshots is refused too. The member does not need
//! it, and another one can: a member on an empty log directory is caught up from position
//! 0 alone, by a leader whose log begins there (ADR 0215).
//!
//! The newest snapshot of each state is kept for another reason: where the log below it is
//! gone, it is the only copy on this member of what that log held (work item 858).
//!
//! What it reads: the member's counters, where the driver hosts one, and, in the log
//! directory, the member's lists of its log's recordings and of its snapshots, and the
//! catalog. No client is told where its driver records, so a log directory that is not
//! the one the member runs on has to be found out. Where the driver hosts a member, the
//! directory's list has to be that member's and to name the recording the member records
//! its log into, and the directory's catalog has to hold that one live, of the session the
//! driver records. An older directory of the same member, left by a start on another one,
//! has its list too. So every other answer refuses every cut, whatever the recording is,
//! and so does a member that records no live log, since nothing proves a directory then.

use std::path::Path;

use cavalry_log::catalog::CatalogReader;
use cavalry_log::recordings::Listing;
use cavalry_log::snapshots;
use cavalry_shm::counters::generated::{
    CLUSTER_LOG_RECORDING_ID, CLUSTER_ROLE, CLUSTER_SERVICE_SNAPSHOTS_PASSED_OVER,
    CLUSTER_SNAPSHOTS_PASSED_OVER, RECORDING_POSITION,
};
use cavalry_shm::counters::{CounterId, CountersReader};

/// Where the refusals, and what to do in the place of a cut, are explained.
const DOC: &str = cavalry_proto::doc_url!("how-to/run-a-cluster", "free-room-on-a-members-disk");

/// What `cavalry record` was asked to do to a recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cut {
    Stop,
    Truncate,
    Purge,
    Delete,
}

impl Cut {
    const fn flag(self) -> &'static str {
        match self {
            Cut::Stop => "--stop",
            Cut::Truncate => "--truncate",
            Cut::Purge => "--purge",
            Cut::Delete => "--delete",
        }
    }
}

/// What the counters say of the member a driver hosts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Hosted {
    member_id: i32,
    /// `cluster.log_recording_id`: −1 while the member records no live log.
    live: i64,
    /// The session of that recording, as the driver's `recording.position` names it.
    live_session: Option<i32>,
    /// Whether the service beside the member started from a snapshot, or passed one over:
    /// it adds its `cluster.service_snapshots_passed_over` only then.
    service_started_from_one: bool,
    /// Snapshots that the member's start, or its service's, passed over: the log was
    /// read from an older one, and the next start does so again.
    passed_over: i64,
}

impl Hosted {
    /// The member on the driver, `None` when it hosts none. A counter that a member has
    /// not added yet reads as the value that allows nothing.
    fn read(counters: &CountersReader) -> Option<Self> {
        let find = |type_id: CounterId, key: &[u8]| {
            (0..counters.capacity()).find_map(|id| {
                let record = counters.record(id).ok().flatten()?;
                (record.type_id() == type_id.0 && record.key().starts_with(key))
                    .then(|| (id, record.key().first_chunk::<4>().copied()))
            })
        };
        let member_id = i32::from_le_bytes(find(CLUSTER_ROLE, &[])?.1?);
        let gauge = |type_id: CounterId| {
            let (id, _) = find(type_id, &member_id.to_le_bytes())?;
            counters.read_acquire(id).ok()
        };
        let live = gauge(CLUSTER_LOG_RECORDING_ID).unwrap_or(-1);
        // The label: the name, the recording id, the session id and the stream id.
        let live_session = find(RECORDING_POSITION, &live.to_le_bytes()).and_then(|(id, _)| {
            let record = counters.record(id).ok().flatten()?;
            record.label().split_whitespace().nth(2)?.parse().ok()
        });
        let of_the_service = gauge(CLUSTER_SERVICE_SNAPSHOTS_PASSED_OVER);
        Some(Self {
            member_id,
            live,
            live_session,
            service_started_from_one: of_the_service.is_some(),
            passed_over: gauge(CLUSTER_SNAPSHOTS_PASSED_OVER)
                .unwrap_or(1)
                .saturating_add(of_the_service.unwrap_or(0)),
        })
    }
}

/// Whether `cut` may be sent for `recording_id`: never for a recording of a member's log,
/// nor for a snapshot of a member's that a start can need. The error is the message to
/// print; nothing was sent.
pub(crate) fn may_cut(
    counters: &CountersReader,
    log_dir: Option<&Path>,
    cut: Cut,
    recording_id: i64,
) -> Result<(), String> {
    judge(Hosted::read(counters), log_dir, cut, recording_id)
}

fn judge(
    hosted: Option<Hosted>,
    log_dir: Option<&Path>,
    cut: Cut,
    recording_id: i64,
) -> Result<(), String> {
    let flag = cut.flag();
    let listing = match log_dir.map(Listing::read).transpose() {
        Ok(listing) => listing.flatten(),
        Err(error) => {
            return Err(format!(
                "{flag} {recording_id} was not sent: whether recording {recording_id} is part \
                 of a cluster member's log cannot be told, since the list of that log's \
                 recordings cannot be read: {error}; see {DOC}"
            ));
        }
    };
    if let Some(hosted) = hosted {
        let of_the_member = listing
            .as_ref()
            .filter(|listing| listing.member_id == hosted.member_id);
        // The gauge still names a recording that stopped by itself, and the driver keeps no
        // counter of it.
        if of_the_member.is_some() && (hosted.live < 0 || hosted.live_session.is_none()) {
            return Err(format!(
                "{flag} {recording_id} was not sent: the driver hosts cluster member {}, which \
                 records no live log now: it is in an election, it catches up, or its recording \
                 stopped, as on a full disk. So nothing shows that the log directory read is the \
                 one it runs on, and no recording on this driver is cut meanwhile, another \
                 program's included. Wait until `cavalry doctor` says `election closed` for the \
                 member, and give the command again. When the disk is full, do not wait: free room \
                 in another way; see {DOC}",
                hosted.member_id
            ));
        }
        let own = of_the_member.is_some_and(|listing| {
            names(listing, hosted.live) && log_dir.is_some_and(|dir| records_into(hosted, dir))
        });
        if !own {
            let directory = match log_dir {
                Some(log_dir) => {
                    format!("{} is not that member's log directory", log_dir.display())
                }
                None => "no log directory is known".to_string(),
            };
            return Err(format!(
                "{flag} {recording_id} was not sent: the driver hosts cluster member {}, and \
                 {directory}, so whether recording {recording_id} is part of the member's log \
                 cannot be told. Name the log directory that `cavalry run` records into on \
                 this host with --log-dir; see {DOC}",
                hosted.member_id
            ));
        }
    }
    let Some(listing) = listing.filter(|listing| names(listing, recording_id)) else {
        return match log_dir {
            Some(log_dir) => may_cut_a_snapshot(hosted, log_dir, flag, recording_id),
            None => Ok(()),
        };
    };
    Err(format!(
        "{flag} {recording_id} was not sent: recording {recording_id} is part of cluster \
         member {}'s log, and no part of it is to be cut: entries that the cluster answered \
         can be lost, or a member that loses its log directory cannot come back. To end the \
         member's recording, stop the member. When its disk fills, move the member to a \
         larger one{}; see {DOC}",
        listing.member_id,
        unhosted(hosted, log_dir)
    ))
}

/// Whether the catalog in `log_dir` holds the recording of the member's live log, live and
/// of the session that the driver records. A directory the member ran on before can name
/// the same id, since a new directory counts its recordings from 0 again.
fn records_into(hosted: Hosted, log_dir: &Path) -> bool {
    CatalogReader::open(log_dir)
        .ok()
        .and_then(|catalog| catalog.get(hosted.live).ok().flatten())
        .is_some_and(|found| found.is_live() && Some(found.session_id()) == hosted.live_session)
}

/// Whether a recording that is not of the log may be cut, for the snapshot it may hold.
/// The newest of each state may not. An older one may while the member runs and no start
/// passed a newer one over, since a start that cannot read the newest takes the one before.
fn may_cut_a_snapshot(
    hosted: Option<Hosted>,
    log_dir: &Path,
    flag: &str,
    recording_id: i64,
) -> Result<(), String> {
    let listing = match snapshots::Listing::read(log_dir) {
        Ok(Some(listing)) => listing,
        Ok(None) => return Ok(()),
        Err(error) => {
            return Err(format!(
                "{flag} {recording_id} was not sent: whether recording {recording_id} holds a \
                 snapshot of a cluster member cannot be told, since the list of its snapshots \
                 cannot be read: {error}; see {DOC}"
            ));
        }
    };
    let why = match listing.is_newest(recording_id) {
        None => return Ok(()),
        Some(true) => {
            "it is the newest of its state: the member's next start begins from it, and where the log \
             below it is gone it is this member's only copy of what that log held. It can go \
             once the member lists a newer one, which `cavalry snapshot` asks the cluster for"
        }
        Some(false)
            if hosted.is_none_or(|hosted| {
                hosted.passed_over > 0 || !hosted.service_started_from_one
            }) =>
        {
            "a start can need it: the member does not run, or a start passed a newer one over, \
             or the service beside it has not started from a snapshot yet \
             (cluster.snapshots_passed_over, cluster.service_snapshots_passed_over). Start \
             them, and cut this one once both counters are there and 0"
        }
        Some(false) => return Ok(()),
    };
    Err(format!(
        "{flag} {recording_id} was not sent: recording {recording_id} holds a snapshot of \
         cluster member {}, and {why}{}; see {DOC}",
        listing.member_id,
        unhosted(hosted, Some(log_dir))
    ))
}

/// What a refusal adds where the driver hosts no member: nothing says then that the
/// directory whose files were read is the driver's own, so it is named, with the flag.
fn unhosted(hosted: Option<Hosted>, log_dir: Option<&Path>) -> String {
    match (hosted, log_dir) {
        (None, Some(log_dir)) => format!(
            ". That is read in {}, and this driver hosts no member now: when it records into \
             another directory, name that one with --log-dir",
            log_dir.display()
        ),
        _ => String::new(),
    }
}

fn names(listing: &Listing, recording_id: i64) -> bool {
    listing
        .entries
        .iter()
        .any(|entry| entry.recording_id == recording_id)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use cavalry_log::catalog::CatalogWriter;
    use cavalry_log::layout::Recording;
    use cavalry_log::recordings::{ListedRecording, RecordingsFile};
    use cavalry_shm::counters::{Counter, CountersFile};

    use super::*;

    const CUTS: [Cut; 4] = [Cut::Stop, Cut::Truncate, Cut::Purge, Cut::Delete];

    /// A log directory with four recordings in its catalog. Recordings 0, 1 and 3 hold
    /// member 1's log, 0 to 6400, 3200 to 12800 and, live, from 12800 on; recording 2 is
    /// another program's.
    struct Dir(PathBuf);

    impl Dir {
        fn new(test: &str) -> Self {
            let dir = Self::without_a_list(test);
            RecordingsFile::open(&dir.0, 1)
                .expect("the list")
                .write(
                    0,
                    [(0, 0), (1, 3200), (3, 12800)].map(|(recording_id, start_position)| {
                        ListedRecording {
                            recording_id,
                            start_position,
                        }
                    }),
                )
                .expect("written");
            dir
        }

        fn without_a_list(test: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("cavalry-member-log-{}-{test}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("the directory");
            let mut catalog = CatalogWriter::open(&path, 1).expect("the catalog");
            for (recording_id, start_position) in [(0, 0), (1, 3200), (2, 0), (3, 12800)] {
                catalog
                    .add(&Recording {
                        recording_id,
                        start_timestamp: 1,
                        start_position,
                        initial_term_id: 1,
                        term_length: 65536,
                        mtu_length: 1408,
                        session_id: 1,
                        stream_id: 1001,
                        channel: "cavalry:ipc",
                        source_identity: "cavalry:ipc",
                    })
                    .expect("a slot");
            }
            for (recording_id, stop_position) in [(0, 6400), (1, 12800), (2, 64)] {
                catalog
                    .stop(recording_id, stop_position, 2)
                    .expect("stopped");
            }
            Self(path)
        }

        fn judge(&self, hosted: Option<Hosted>, cut: Cut, recording_id: i64) -> Result<(), String> {
            judge(hosted, Some(&self.0), cut, recording_id)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A member that runs, whose service started from a snapshot, and no start passed one
    /// over: nothing but the rule refuses a cut.
    fn member() -> Option<Hosted> {
        Some(Hosted {
            member_id: 1,
            live: 3,
            live_session: Some(1),
            service_started_from_one: true,
            passed_over: 0,
        })
    }

    /// Adds a counter to `file` with `key` and `label`, as a member or the driver does,
    /// and stores `value` in it.
    fn add(
        file: &mut CountersFile,
        type_id: CounterId,
        key: &[u8],
        label: &str,
        value: i64,
    ) -> Counter {
        let counter = file.allocate(type_id, key, label).expect("allocated");
        counter.store_release(value);
        counter
    }

    /// What the command reads of the member, from a counters file of its own, with the
    /// keys and the labels that the consensus module, its service and the driver's recorder
    /// give their counters: the member id from `cluster.role`'s key, each gauge by the
    /// member id at the start of its key, and the session as the third word of
    /// `recording.position`'s label. A counter that the member has not added yet reads as
    /// the value that allows nothing. Every other test of this file builds `Hosted` by
    /// hand, so a wrong read here would let a cut of a member's live recording through,
    /// or refuse every cut beside a member.
    #[test]
    fn the_member_is_read_from_its_drivers_counters() {
        let dir = Dir(std::env::temp_dir().join(format!(
            "cavalry-member-log-{}-counters",
            std::process::id()
        )));
        let _ = std::fs::remove_dir_all(&dir.0);
        std::fs::create_dir_all(&dir.0).expect("the directory");
        let mut file = CountersFile::create(&dir.0, 1024).expect("the counters file");
        let counters = CountersReader::open(&dir.0).expect("opened");
        let read = || Hosted::read(&counters);

        // The driver's own counters alone: no member.
        assert_eq!(read(), None);

        // Another member's gauges come first in the file, and are passed by for their key.
        let three = 3i32.to_le_bytes();
        add(
            &mut file,
            CLUSTER_LOG_RECORDING_ID,
            &three,
            "cluster.log_recording_id 3",
            4,
        );
        add(
            &mut file,
            CLUSTER_SNAPSHOTS_PASSED_OVER,
            &three,
            "cluster.snapshots_passed_over 3",
            0,
        );
        add(
            &mut file,
            CLUSTER_SERVICE_SNAPSHOTS_PASSED_OVER,
            &three,
            "cluster.service_snapshots_passed_over 3",
            0,
        );
        assert_eq!(read(), None, "no cluster.role");

        // Member 2 has added its role and nothing else yet.
        let two = 2i32.to_le_bytes();
        let role = add(&mut file, CLUSTER_ROLE, &two, "cluster.role 2", 0);
        let nothing_yet = Hosted {
            member_id: 2,
            live: -1,
            live_session: None,
            service_started_from_one: false,
            passed_over: 1,
        };
        assert_eq!(read(), Some(nothing_yet));

        // It records its log into recording 5, whose counters the driver has not added
        // yet. Then the recorder adds another recording's, and then those of recording 5,
        // of session -7 on stream 100, with the label of `conductor.rs`.
        let log = add(
            &mut file,
            CLUSTER_LOG_RECORDING_ID,
            &two,
            "cluster.log_recording_id 2",
            5,
        );
        let unproved = Hosted {
            live: 5,
            ..nothing_yet
        };
        assert_eq!(read(), Some(unproved));
        add(
            &mut file,
            RECORDING_POSITION,
            &4i64.to_le_bytes(),
            "recording.position 4 9 100",
            64,
        );
        assert_eq!(read(), Some(unproved), "another recording's session");
        add(
            &mut file,
            RECORDING_POSITION,
            &5i64.to_le_bytes(),
            "recording.position 5 -7 100",
            128,
        );
        let recording = Hosted {
            live_session: Some(-7),
            ..unproved
        };
        assert_eq!(read(), Some(recording));

        // The member's start took its newest snapshot, and its service has not started.
        let own = add(
            &mut file,
            CLUSTER_SNAPSHOTS_PASSED_OVER,
            &two,
            "cluster.snapshots_passed_over 2",
            0,
        );
        let started = Hosted {
            passed_over: 0,
            ..recording
        };
        assert_eq!(read(), Some(started));

        // The service started from a snapshot too.
        let service = add(
            &mut file,
            CLUSTER_SERVICE_SNAPSHOTS_PASSED_OVER,
            &two,
            "cluster.service_snapshots_passed_over 2",
            0,
        );
        let both = Hosted {
            service_started_from_one: true,
            ..started
        };
        assert_eq!(read(), Some(both));

        // The snapshots that either start passed over are counted together.
        own.store_release(1);
        service.store_release(2);
        let passed = Hosted {
            passed_over: 3,
            ..both
        };
        assert_eq!(read(), Some(passed));

        // In an election the member records no live log.
        log.store_release(-1);
        assert_eq!(
            read(),
            Some(Hosted {
                live: -1,
                live_session: None,
                ..passed
            })
        );

        // The member stopped, and its counters were freed.
        file.free(role.id(), 0).expect("freed");
        assert_eq!(read(), None);
    }

    #[track_caller]
    fn refused(judged: Result<(), String>, why: &str) {
        let message = judged.expect_err("refused");
        assert!(message.contains(why), "{message}");
        assert!(message.contains("was not sent"), "{message}");
        assert!(message.ends_with(&format!("; see {DOC}")), "{message}");
    }

    #[test]
    fn a_recording_of_no_members_log_is_cut_as_before() {
        let alone = Dir::without_a_list("alone");
        let beside = Dir::new("beside");
        for cut in CUTS {
            assert_eq!(alone.judge(None, cut, 0), Ok(()));
            assert_eq!(judge(None, None, cut, 0), Ok(()));
            assert_eq!(beside.judge(member(), cut, 2), Ok(()));
        }
    }

    #[test]
    fn a_members_log_is_never_cut() {
        let dir = Dir::new("never");
        for cut in CUTS {
            // The first recording, the next, and the live one.
            for recording_id in [0, 1, 3] {
                // With the member running, and down.
                for hosted in [member(), None] {
                    refused(
                        dir.judge(hosted, cut, recording_id),
                        "is part of cluster member 1's log",
                    );
                }
            }
        }
    }

    #[test]
    fn beside_a_member_a_log_directory_that_is_not_its_own_refuses_every_cut() {
        let listless = Dir::without_a_list("listless");
        let other = Dir::new("other");
        let another = Some(Hosted {
            member_id: 2,
            live: -1,
            ..member().expect("a member")
        });
        // The same member's directory from before, without its live recording.
        let stale = member().map(|hosted| Hosted { live: 9, ..hosted });
        // The same, and its ids meet those of the directory the member runs on now: the
        // recording of the id is of another session, or it has stopped.
        let met = member().map(|hosted| Hosted {
            live_session: Some(2),
            ..hosted
        });
        let met_stopped = member().map(|hosted| Hosted { live: 1, ..hosted });
        // Its recording stopped by itself, as on a full disk, and the gauge names it still.
        let stopped = member().map(|hosted| Hosted {
            live_session: None,
            ..hosted
        });
        // In an election the member records no live log, so nothing proves a directory.
        let electing = member().map(|hosted| Hosted {
            live: -1,
            live_session: None,
            ..hosted
        });
        for cut in CUTS {
            refused(listless.judge(member(), cut, 2), "with --log-dir");
            refused(other.judge(another, cut, 2), "with --log-dir");
            refused(other.judge(stale, cut, 2), "with --log-dir");
            refused(other.judge(met, cut, 2), "with --log-dir");
            refused(other.judge(met_stopped, cut, 2), "with --log-dir");
            refused(other.judge(electing, cut, 2), "records no live log now");
            refused(other.judge(stopped, cut, 2), "records no live log now");
            refused(judge(member(), None, cut, 2), "no log directory is known");
        }
    }

    #[test]
    fn no_snapshot_that_a_start_can_need_is_cut() {
        let dir = Dir::new("snapshots");
        // Recording 2 holds the member's own snapshot, and recording 5 a later one: the
        // file alone is read, so the catalog need not have it.
        let snapshot = |recording_id, log_position| snapshots::ListedSnapshot {
            recording_id,
            leadership_term_id: 0,
            term_base_log_position: 0,
            log_position,
            timestamp: 1,
            service_id: snapshots::CONSENSUS_MODULE,
        };
        let mut file = snapshots::SnapshotsFile::open(&dir.0, 1).expect("the list");
        file.list(snapshot(2, 640)).expect("listed");
        for cut in CUTS {
            refused(dir.judge(member(), cut, 2), "the newest of its state");
            refused(dir.judge(None, cut, 2), "the newest of its state");
            // One that no file names is another program's.
            assert_eq!(dir.judge(member(), cut, 9), Ok(()));
        }
        file.list(snapshot(5, 1280)).expect("listed");
        let passed = member().map(|hosted| Hosted {
            passed_over: 1,
            ..hosted
        });
        let unstarted = member().map(|hosted| Hosted {
            service_started_from_one: false,
            ..hosted
        });
        for cut in CUTS {
            refused(dir.judge(member(), cut, 5), "the newest of its state");
            assert_eq!(dir.judge(member(), cut, 2), Ok(()));
            refused(dir.judge(passed, cut, 2), "a start can need it");
            refused(dir.judge(unstarted, cut, 2), "a start can need it");
            refused(dir.judge(None, cut, 2), "a start can need it");
        }
        drop(file);
        std::fs::write(snapshots::SnapshotsFile::path_in(&dir.0), b"damage").expect("written");
        refused(
            dir.judge(member(), Cut::Delete, 2),
            "the list of its snapshots cannot be read",
        );
    }

    #[test]
    fn a_list_that_cannot_be_read_refuses_every_cut() {
        let dir = Dir::new("damaged");
        std::fs::write(RecordingsFile::path_in(&dir.0), b"damage").expect("written");
        for cut in CUTS {
            refused(dir.judge(None, cut, 2), "cannot be read");
        }
    }
}
