//! A member whose last recordings of the log were deleted gives no vote until it has
//! caught up (`spec/cluster.md`, "A member's start"; ADR 0213; work item 853; CLAUDE.md,
//! invariant 1).
//!
//! Its record of terms is whole, so its log does not read as empty and ADR 0145's rule
//! for a lost log directory does not see it. What its start does see is a list that
//! names recordings the driver's catalog lacks.

mod elected_cluster;

use cavalry_raft::memory::Cluster;
use cavalry_raft::{ElectionState, Role};
use elected_cluster::{Safety, elected, holds, settled};

/// An entry every member holds.
const BY_ALL: &[u8] = b"committed by all three";

/// An entry the leader and the member whose recordings are deleted committed, while the
/// third was stopped.
const BY_TWO: &[u8] = b"committed by two";

/// The leader and one follower commit [`BY_TWO`] while the third member is stopped, in a
/// recording of its own when `a_second_recording`. Returns the leader, that follower,
/// the third, and where the entry begins.
fn committed_by_two(
    seed: u64,
    a_second_recording: bool,
    safety: &mut Safety,
) -> (Cluster, [i32; 3], i64) {
    let (mut cluster, leader) = elected(seed, safety);
    let [with, behind] = [(leader + 1) % 3, (leader + 2) % 3];
    let end = cluster.offer(BY_ALL).expect("the leader appends");
    safety.run_until(&mut cluster, 2_000, "all three commit", |cluster| {
        [leader, with, behind]
            .iter()
            .all(|&id| cluster.commit_position(id) >= Some(end))
    });
    cluster.halt(behind);
    if a_second_recording {
        cluster.end_recording(with);
    }
    let end_by_two = cluster.offer(BY_TWO).expect("the leader appends");
    safety.run_until(&mut cluster, 2_000, "two commit", |cluster| {
        [leader, with]
            .iter()
            .all(|&id| cluster.commit_position(id) >= Some(end_by_two))
    });
    assert!(!holds(&cluster.log(behind), BY_TWO));
    (cluster, [leader, with, behind], end)
}

/// The leader is lost, and the member whose recordings were deleted and the one that was
/// behind start: neither holds [`BY_TWO`], so nobody may lead. Then the leader is back,
/// the entry is there, the member catches up, and it votes again. With its only
/// recording deleted and with the last of two, and started once and twice, since the
/// first start writes the list anew and the second finds nothing missing.
#[test]
fn a_member_whose_last_recordings_were_deleted_elects_nobody_without_a_committed_entry() {
    for a_second_recording in [false, true] {
        for starts in [1, 2] {
            for seed in 1..=5 {
                let mut safety = Safety::new(&[0, 1, 2]);
                let (mut cluster, [leader, with, behind], end) =
                    committed_by_two(seed, a_second_recording, &mut safety);
                cluster.halt(leader);
                let from = if a_second_recording { end } else { 0 };
                safety.delete_recordings(&mut cluster, with, from);
                assert_eq!(cluster.append_position(with), Some(from));
                for _ in 1..starts {
                    safety.run(&mut cluster, 50);
                    safety.restart(&mut cluster, with);
                }
                cluster.resume(behind);
                for _ in 0..90_000 {
                    safety.run(&mut cluster, 1);
                    for id in [with, behind] {
                        assert_ne!(
                            cluster.role(id),
                            Some(Role::Leader),
                            "seed {seed}, {starts} starts, a second recording \
                             {a_second_recording}: member {id} leads without a committed \
                             entry"
                        );
                    }
                }
                let member = cluster.member(with).expect("a member");
                assert!(member.vote_floor() >= 0, "it withholds");

                cluster.resume(leader);
                safety.run_until(&mut cluster, 90_000, "all three follow", |cluster| {
                    settled(cluster, &[0, 1, 2])
                });
                let last = cluster.offer(b"after").expect("the leader appends");
                safety.run_until(&mut cluster, 20_000, "all three commit", |cluster| {
                    (0..3).all(|id| cluster.commit_position(id) >= Some(last))
                });
                for id in 0..3 {
                    assert!(holds(&cluster.log(id), BY_TWO), "member {id}");
                }
                safety.run_until(&mut cluster, 20_000, "it votes again", |cluster| {
                    cluster.member(with).expect("a member").vote_floor() == -1
                });
            }
        }
    }
}

/// A start that finds every recording its list names takes no floor: a member that was
/// stopped and started votes at once, and two of three elect.
#[test]
fn a_member_that_kept_its_recordings_votes_at_once() {
    for seed in 1..=5 {
        let mut safety = Safety::new(&[0, 1, 2]);
        let (mut cluster, [leader, with, behind], _) = committed_by_two(seed, true, &mut safety);
        cluster.halt(leader);
        safety.restart(&mut cluster, with);
        assert_eq!(cluster.member(with).expect("a member").vote_floor(), -1);
        cluster.resume(behind);
        safety.run_until(&mut cluster, 90_000, "the two elect", |cluster| {
            [with, behind]
                .iter()
                .all(|&id| cluster.election_state(id) == Some(ElectionState::Closed))
        });
        assert!(holds(&cluster.log(with), BY_TWO));
    }
}
