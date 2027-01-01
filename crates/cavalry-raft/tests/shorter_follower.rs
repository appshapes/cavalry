//! A new leader whose log is longer than that of every other running voter closes its
//! election and commits (`spec/cluster.md`, "The commit position" and states 5, 8 and 9;
//! ADR 0214; work item 857; CLAUDE.md, invariant 3).
//!
//! The leader appends its term's first entry only once a member has joined its log, since a
//! publication with no receiver takes nothing. A member that replicated to the leader's base
//! joins only once it was told that its log is committed to there. So the leader says so as
//! soon as a quorum has recorded its term, and not first when its election has closed.

mod elected_cluster;

use cavalry_raft::ElectionState;
use cavalry_raft::memory::Cluster;
use elected_cluster::{Safety, holds};

/// How many of the last leader's entries the shorter logs lack.
const LACKED: [u32; 3] = [1, 2, 50];

/// An entry that only the members with the longer log hold when the leader is lost.
const LACKED_ENTRY: &[u8] = b"held by some";

/// Whether all of `ids` have closed their elections under a leader among them.
fn closed(cluster: &Cluster, ids: &[i32]) -> bool {
    ids.iter()
        .all(|&id| cluster.election_state(id) == Some(ElectionState::Closed))
        && cluster.leader().is_some_and(|id| ids.contains(&id))
}

/// A cluster of `voters` in which every vote floor is cleared, then `lacked` entries that
/// the members of `behind` do not receive, and that no other follower was told is committed.
/// Returns the cluster, its leader, the members that are behind and where the log ends.
fn uneven(
    voters: i32,
    behind: usize,
    lacked: u32,
    seed: u64,
    safety: &mut Safety,
) -> (Cluster, i32, Vec<i32>, i64) {
    let ids: Vec<i32> = (0..voters).collect();
    let mut cluster = Cluster::with_election(&ids, seed).expect("the members");
    safety.run_until(&mut cluster, 90_000, "a leader", |cluster| {
        closed(cluster, &ids)
    });
    let leader = cluster.leader().expect("a leader");
    let first = cluster.offer(b"held by all").expect("the leader appends");
    safety.run_until(&mut cluster, 30_000, "every member votes", |cluster| {
        ids.iter().all(|&id| {
            cluster.commit_position(id) >= Some(first)
                && cluster.member(id).expect("a member").vote_floor() == -1
        })
    });
    let behind: Vec<i32> = (1..)
        .map(|next| (leader + next) % voters)
        .take(behind)
        .collect();
    for &id in &behind {
        cluster.halt(id);
    }
    let mut end = 0;
    for _ in 0..lacked {
        end = cluster.offer(LACKED_ENTRY).expect("the leader appends");
    }
    let with: Vec<i32> = ids
        .iter()
        .copied()
        .filter(|id| *id != leader && !behind.contains(id))
        .collect();
    // The leader too: what it has appended and its driver has not recorded goes with a start.
    safety.run_until(&mut cluster, 2_000, "the others hold them", |cluster| {
        with.iter()
            .chain([&leader])
            .all(|&id| cluster.append_position(id) >= Some(end))
    });
    for &id in &with {
        assert!(
            cluster.commit_position(id) < Some(end),
            "seed {seed}: member {id} was told"
        );
    }
    (cluster, leader, behind, end)
}

/// Offers an entry and runs until each of `ids` knows it as committed and holds what the
/// last leader's log ended with.
fn commits(cluster: &mut Cluster, ids: &[i32], safety: &mut Safety) {
    let after = cluster.offer(b"after").expect("the new leader appends");
    safety.run_until(cluster, 2_000, "they commit", |cluster| {
        ids.iter()
            .all(|&id| cluster.commit_position(id) >= Some(after))
    });
    for &id in ids {
        assert!(holds(&cluster.log(id), LACKED_ENTRY), "member {id}");
    }
}

/// The leader is lost, and every other voter but one lacks the end of that one's log: of
/// three voters one is behind, and of five three are, two of which run.
#[test]
fn a_leader_whose_log_no_running_follower_holds_commits() {
    for (voters, behind) in [(3, 1), (5, 3)] {
        for lacked in LACKED {
            for seed in 1..=10 {
                let ids: Vec<i32> = (0..voters).collect();
                let mut safety = Safety::with_services(&ids);
                let (mut cluster, leader, behind, end) =
                    uneven(voters, behind, lacked, seed, &mut safety);
                cluster.halt(leader);
                // Started again and not resumed: nothing of the lost leader's log reaches
                // it. Of five voters one stays away, so that a quorum and no more runs.
                let back = if voters == 5 { 2 } else { 1 };
                for &id in behind.iter().take(back) {
                    safety.restart(&mut cluster, id);
                    assert!(cluster.append_position(id) < Some(end));
                }
                let running: Vec<i32> = ids
                    .iter()
                    .copied()
                    .filter(|id| *id != leader && !behind.iter().skip(back).any(|away| away == id))
                    .collect();
                safety.run_until(&mut cluster, 90_000, "they close", |cluster| {
                    closed(cluster, &running)
                });
                commits(&mut cluster, &running, &mut safety);
            }
        }
    }
}

/// The leader is never stopped. Every follower is away for 15 s, in which it gives up the lead,
/// and comes back without the end of its log. With two voters that is how a voter is replaced
/// (`docs/how-to/promote-a-standby.md`).
#[test]
fn a_leader_that_never_stopped_commits_once_its_followers_are_back() {
    for voters in [2, 3] {
        for lacked in LACKED {
            for seed in 1..=10 {
                let ids: Vec<i32> = (0..voters).collect();
                let mut safety = Safety::with_services(&ids);
                let (mut cluster, leader, behind, end) =
                    uneven(voters, ids.len() - 1, lacked, seed, &mut safety);
                safety.run(&mut cluster, 15_000);
                assert_eq!(
                    cluster.leader(),
                    None,
                    "seed {seed}: it leads without a quorum"
                );
                for &id in &behind {
                    safety.restart(&mut cluster, id);
                    assert!(cluster.append_position(id) < Some(end));
                }
                safety.run_until(&mut cluster, 90_000, "they close", |cluster| {
                    closed(cluster, &ids)
                });
                assert_eq!(
                    cluster.leader(),
                    Some(leader),
                    "seed {seed}: the longest log"
                );
                commits(&mut cluster, &ids, &mut safety);
            }
        }
    }
}

/// Every member starts again on the log it kept, one of them with more than the others, and
/// none with a commit position it was told.
#[test]
fn members_that_all_start_again_on_uneven_logs_commit() {
    for (voters, behind) in [(2, 1), (3, 2), (5, 4)] {
        for lacked in LACKED {
            for seed in 1..=10 {
                let ids: Vec<i32> = (0..voters).collect();
                let mut safety = Safety::with_services(&ids);
                let (mut cluster, last, behind, end) =
                    uneven(voters, behind, lacked, seed, &mut safety);
                for &id in &ids {
                    safety.restart(&mut cluster, id);
                }
                assert_eq!(cluster.append_position(last), Some(end));
                for &id in &behind {
                    assert!(cluster.append_position(id) < Some(end));
                }
                safety.run_until(&mut cluster, 90_000, "they close", |cluster| {
                    closed(cluster, &ids)
                });
                commits(&mut cluster, &ids, &mut safety);
            }
        }
    }
}

/// The page's sentence itself: during an election the leader's commit position stays where
/// it was until a quorum has recorded its term, and then it is the term's base, told to the
/// follower before the election has closed.
#[test]
fn the_commit_position_becomes_the_terms_base_in_the_election_and_not_before_a_quorum() {
    for lacked in LACKED {
        for seed in 1..=10 {
            let mut safety = Safety::with_services(&[0, 1, 2]);
            let (mut cluster, last, behind, end) = uneven(3, 1, lacked, seed, &mut safety);
            let behind = behind[0];
            let next = 3 - last - behind;
            let known = cluster.commit_position(next).expect("a member");
            assert!(known < end);
            cluster.halt(last);
            safety.restart(&mut cluster, behind);
            let (mut before, mut raised, mut told) = (0, 0, 0);
            for _ in 0..90_000 {
                safety.run(&mut cluster, 1);
                let state = cluster.election_state(next);
                if state == Some(ElectionState::Closed) && cluster.leader() == Some(next) {
                    break;
                }
                if cluster.leader() != Some(next) {
                    continue;
                }
                let term = cluster.member(next).expect("a member").leadership_term_id();
                let recorded = cluster
                    .record_of_terms(behind)
                    .is_some_and(|(terms, _)| terms.contains(&(term, end)));
                let commit = cluster.commit_position(next).expect("a member");
                if recorded {
                    assert!(commit == known || commit == end, "seed {seed}: {commit}");
                } else {
                    assert_eq!(commit, known, "seed {seed}: no quorum has recorded it");
                    before += 1;
                }
                raised += u32::from(commit == end);
                told += u32::from(cluster.commit_position(behind) == Some(end));
            }
            assert_eq!(cluster.leader(), Some(next), "seed {seed}");
            assert!(
                before > 0 && raised > 0 && told > 0,
                "seed {seed}: {before} steps before a quorum, {raised} raised, {told} told"
            );
        }
    }
}

/// The follower holds the new leader's whole log already, and has not recorded its term.
/// That a quorum holds the base is not enough to tell it as committed: a member of a term
/// between, whose log is shorter, could still be elected by a member that has not recorded
/// the new one. So the leader tells nothing until the follower has.
#[test]
fn a_base_that_a_quorum_holds_is_not_told_before_the_quorum_has_recorded_the_term() {
    for entries in LACKED {
        for seed in 1..=10 {
            let mut safety = Safety::with_services(&[0, 1, 2]);
            let (mut cluster, last, _, end) = uneven(3, 0, entries, seed, &mut safety);
            cluster.halt(last);
            let running = [(last + 1) % 3, (last + 2) % 3];
            let mut before = 0;
            for _ in 0..90_000 {
                safety.run(&mut cluster, 1);
                let Some(next) = cluster.leader().filter(|id| running.contains(id)) else {
                    continue;
                };
                if cluster.election_state(next) == Some(ElectionState::Closed) {
                    break;
                }
                let follower = 3 - last - next;
                assert_eq!(cluster.append_position(follower), Some(end), "seed {seed}");
                let term = cluster.member(next).expect("a member").leadership_term_id();
                let recorded = cluster
                    .record_of_terms(follower)
                    .is_some_and(|(terms, _)| terms.iter().any(|&(held, _)| held == term));
                if !recorded {
                    before += 1;
                    assert!(
                        cluster.commit_position(next) < Some(end),
                        "seed {seed}: told before the follower has recorded term {term}"
                    );
                }
            }
            assert!(
                before > 0,
                "seed {seed}: the follower had recorded it at once"
            );
            commits(&mut cluster, &running, &mut safety);
        }
    }
}

/// A leader tells its term's base as committed, and stops before its election has closed.
/// The last leader comes back with that whole log and an entry more, which no other member
/// ever held. It is the follower that recorded the new term that leads, and every entry
/// below the position it was told stays; the entry more goes.
#[test]
fn what_an_election_that_failed_told_as_committed_stays_committed() {
    const ALONE: &[u8] = b"held by the last leader alone";
    for lacked in LACKED {
        for seed in 1..=10 {
            let mut safety = Safety::with_services(&[0, 1, 2]);
            let (mut cluster, last, behind, end) = uneven(3, 1, lacked, seed, &mut safety);
            let behind = behind[0];
            let next = 3 - last - behind;
            cluster.cut(last);
            cluster.offer(ALONE).expect("it still leads");
            safety.run(&mut cluster, 5);
            assert!(cluster.append_position(last) > Some(end));
            assert_eq!(cluster.append_position(next), Some(end));
            cluster.halt(last);
            safety.restart(&mut cluster, behind);
            safety.run_until(&mut cluster, 90_000, "the follower is told", |cluster| {
                cluster.commit_position(behind) >= Some(end)
            });
            assert_eq!(cluster.leader(), Some(next));
            assert_ne!(
                cluster.election_state(next),
                Some(ElectionState::Closed),
                "seed {seed}: told before the election closed"
            );
            cluster.halt(next);
            cluster.heal(last);
            safety.restart(&mut cluster, last);
            let running = [last, behind];
            safety.run_until(&mut cluster, 90_000, "the two close", |cluster| {
                closed(cluster, &running)
            });
            assert_eq!(cluster.leader(), Some(behind), "seed {seed}");
            commits(&mut cluster, &running, &mut safety);
            assert!(!holds(&cluster.log(last), ALONE));
        }
    }
}
