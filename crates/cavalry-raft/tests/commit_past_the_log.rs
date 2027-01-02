//! A member that goes on with a new leader, itself or another, holds no commit position
//! above the end of its own log (`spec/cluster.md`, "The commit position"; ADR 0225; work
//! item 896; CLAUDE.md, invariant 1).
//!
//! A leader tells its followers how far it has committed, also one that is still catching
//! up and holds less. In ordinary running such a member is not elected. It is when the
//! voters that hold the rest have lost their logs: by themselves, or because an operator
//! started them on new log directories (`docs/how-to/run-a-cluster.md`). The entries above
//! its end are gone then. The number must go with them, or each new entry below it is
//! called committed as it is written.

mod elected_cluster;

use cavalry_raft::Role;
use cavalry_raft::memory::Cluster;
use elected_cluster::{Safety, holds, settled};

/// An entry every member holds.
const BY_ALL: &[u8] = b"committed by all";

/// The entry that the new leader takes while too few others hear it.
const ALONE: &[u8] = b"taken while no quorum hears the leader";

/// A cluster of `voters` in which the ones of `behind` were away, are catching up an
/// entry a step, and have been told a commit position far past the end of their own logs.
/// Then every other voter is started on a new log directory. Returns the cluster once the
/// election after that has closed on every member and each has joined the log and votes
/// again, the end of the longest log that was left, and for the leader the bytes between
/// the end of its own log and the commit position it had been told. What the cluster had
/// committed above it is given up, so nothing here runs under the check of an earlier
/// [`Safety`].
fn led_by_one_that_was_behind(voters: i32, behind: i32, seed: u64) -> (Cluster, i32, i64, i64) {
    let ids: Vec<i32> = (0..voters).collect();
    let mut safety = Safety::new(&ids);
    let mut cluster = Cluster::with_election(&ids, seed).expect("the members");
    safety.run_until(&mut cluster, 90_000, "a leader", |cluster| {
        settled(cluster, &ids)
    });
    let first = cluster.leader().expect("a leader");
    let by_all = cluster.offer(BY_ALL).expect("the leader appends");
    safety.run_until(&mut cluster, 5_000, "all commit", |cluster| {
        ids.iter()
            .all(|&id| cluster.commit_position(id) >= Some(by_all))
    });
    let behind: Vec<i32> = (1..=behind).map(|n| (first + n) % voters).collect();
    for &id in &behind {
        cluster.cut(id);
    }
    safety.run(&mut cluster, 15_000);
    let mut end = 0;
    for i in 0..2_000_u32 {
        end = cluster.offer(&i.to_le_bytes()).expect("the leader appends");
        safety.run(&mut cluster, 1);
    }
    safety.run_until(&mut cluster, 5_000, "the others commit", |cluster| {
        cluster.commit_position(first) >= Some(end)
    });
    cluster.set_replay_rate(1);
    for &id in &behind {
        cluster.heal(id);
    }
    let past = |cluster: &Cluster, id: i32| {
        cluster.commit_position(id) >= Some(end) && cluster.append_position(id) < Some(end / 2)
    };
    safety.run_until(&mut cluster, 30_000, "they are told", |cluster| {
        behind.iter().all(|&id| past(cluster, id))
    });
    // The ones that hold the log are lost, each on a new directory in the end.
    let gone: Vec<i32> = ids
        .iter()
        .copied()
        .filter(|id| !behind.contains(id))
        .collect();
    for &id in &gone {
        cluster.halt(id);
    }
    cluster.run_ms(30_000);
    assert!(
        behind.iter().all(|&id| past(&cluster, id)),
        "seed {seed}: the control: each that was behind still holds the number"
    );
    let left = behind
        .iter()
        .map(|&id| cluster.log_end(id))
        .max()
        .unwrap_or(0);
    let told: Vec<(i32, i64)> = behind
        .iter()
        .map(|&id| {
            let commit = cluster.commit_position(id).expect("a member");
            let end = cluster.append_position(id).expect("a log");
            (id, commit - end)
        })
        .collect();
    cluster.set_replay_rate(usize::MAX);
    for &id in &gone {
        cluster.wipe(id);
    }
    let closed = (0..300_000).any(|_| {
        cluster.step();
        settled(&cluster, &ids)
            && ids.iter().all(|&id| {
                cluster
                    .member(id)
                    .is_some_and(|member| member.vote_floor() == -1)
            })
    });
    assert!(closed, "seed {seed}: no election closed");
    let leader = cluster.leader().expect("a leader");
    assert!(
        behind.contains(&leader),
        "seed {seed}: member {leader}, which lost its log, leads"
    );
    assert!(
        left < end / 2,
        "seed {seed}: the entries above {left} are gone"
    );
    let past_its_log = told
        .iter()
        .find(|(id, _)| *id == leader)
        .map_or(0, |&(_, bytes)| bytes);
    (cluster, leader, left, past_its_log)
}

/// The leader was behind, and no other member hears it. The entry it takes is on it alone.
/// The leader stops, the two others elect, and the cluster goes on without the entry. So
/// it must not have been called committed: a service beside the leader is handed what its
/// member calls committed, and a client is answered from it.
#[test]
fn no_entry_that_a_leader_called_committed_is_gone_once_it_stops() {
    for seed in 1..=10 {
        let (mut cluster, leader, _, _) = led_by_one_that_was_behind(3, 1, seed);
        let others: Vec<i32> = (0..3).filter(|&id| id != leader).collect();
        for &id in &others {
            cluster.cut(id);
        }
        let entry = cluster.offer(ALONE).expect("the leader appends");
        let called = (0..5_000).any(|_| {
            cluster.step();
            cluster.commit_position(leader) >= Some(entry)
        });
        cluster.halt(leader);
        // Past the image liveness timeout, 10 s, so that what was on its way is lost.
        cluster.run_ms(11_000);
        for &id in &others {
            cluster.heal(id);
        }
        let led = (0..90_000).any(|_| {
            cluster.step();
            settled(&cluster, &others)
        });
        assert!(led, "seed {seed}: the two others elect");
        let after = cluster.offer(b"after").expect("the leader appends");
        let commits = (0..10_000).any(|_| {
            cluster.step();
            others
                .iter()
                .all(|&id| cluster.commit_position(id) >= Some(after))
        });
        assert!(commits, "seed {seed}: the two others commit");
        assert!(
            others.iter().all(|&id| !holds(&cluster.log(id), ALONE)),
            "seed {seed}: the control: the two others never had the entry"
        );
        assert!(
            !called,
            "seed {seed}: the leader called the entry that ends at {entry} committed, and \
             the cluster goes on without it"
        );
    }
}

/// Five voters, and two were behind: one leads, and the other follows it. The two are no
/// quorum. The follower reads the entry and must not call it committed either, since a
/// service beside it would be handed it.
#[test]
fn a_follower_that_was_told_more_than_it_held_calls_no_entry_committed_before_its_leader() {
    for seed in 1..=10 {
        let (mut cluster, leader, _, _) = led_by_one_that_was_behind(5, 2, seed);
        let follower = (0..5)
            .filter(|&id| id != leader)
            .max_by_key(|&id| cluster.commit_position(id))
            .expect("a follower");
        for id in (0..5).filter(|&id| id != leader && id != follower) {
            cluster.cut(id);
        }
        let entry = cluster.offer(ALONE).expect("the leader appends");
        let mut read = false;
        for _ in 0..5_000 {
            cluster.step();
            read |= cluster.append_position(follower) >= Some(entry);
            for id in [leader, follower] {
                assert!(
                    cluster.commit_position(id) < Some(entry),
                    "seed {seed}: member {id} calls the entry that ends at {entry} \
                     committed, and two of five hold it at most"
                );
            }
        }
        assert!(read, "seed {seed}: the control: the follower has the entry");
    }
}

/// Once the election has closed, every member's commit position is at or below the end of
/// the leader's log, and the cluster commits with all its members.
#[test]
fn the_number_goes_with_the_entries_that_are_gone() {
    for (voters, behind) in [(3, 1), (5, 2)] {
        for seed in 1..=10 {
            let (mut cluster, leader, left, past_its_log) =
                led_by_one_that_was_behind(voters, behind, seed);
            let end = cluster.append_position(leader).expect("a log");
            assert!(end >= left);
            for id in 0..voters {
                assert!(
                    cluster.commit_position(id) <= Some(end),
                    "seed {seed}: member {id} holds a commit position above {end}"
                );
            }
            assert_eq!(cluster.role(leader), Some(Role::Leader));
            // The bytes given up are counted once, by the member that leads: what it had
            // been told less where its own log ended.
            let counted = |id| {
                cluster
                    .counts(id)
                    .expect("a member")
                    .committed_bytes_given_up
            };
            assert!(past_its_log > 0, "seed {seed}");
            assert_eq!(
                i64::try_from(counted(leader)),
                Ok(past_its_log),
                "seed {seed}"
            );
            for id in (0..voters).filter(|&id| id != leader) {
                assert_eq!(counted(id), 0, "seed {seed}: member {id}");
            }
            let after = cluster.offer(b"after").expect("the leader appends");
            let commits = (0..10_000).any(|_| {
                cluster.step();
                (0..voters).all(|id| cluster.commit_position(id) >= Some(after))
            });
            assert!(commits, "seed {seed}: all {voters} commit");
        }
    }
}
