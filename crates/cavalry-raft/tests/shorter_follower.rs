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
    safety.run_until(&mut cluster, 2_000, "the others hold them", |cluster| {
        with.iter()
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
                let mut safety = Safety::new(&ids);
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

/// Every member starts again on the log it kept, one of them with more than the others, and
/// none with a commit position it was told.
#[test]
fn members_that_all_start_again_on_uneven_logs_commit() {
    for (voters, behind) in [(3, 2), (5, 4)] {
        for lacked in LACKED {
            for seed in 1..=10 {
                let ids: Vec<i32> = (0..voters).collect();
                let mut safety = Safety::new(&ids);
                let (mut cluster, _, _, _) = uneven(voters, behind, lacked, seed, &mut safety);
                for &id in &ids {
                    safety.restart(&mut cluster, id);
                }
                safety.run_until(&mut cluster, 90_000, "they close", |cluster| {
                    closed(cluster, &ids)
                });
                commits(&mut cluster, &ids, &mut safety);
            }
        }
    }
}
