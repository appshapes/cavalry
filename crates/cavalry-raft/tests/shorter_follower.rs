//! A new leader whose log is longer than that of every other running voter closes its
//! election and commits (`spec/cluster.md`, states 8 and 9; ADR 0214; work item 857).

mod elected_cluster;

use cavalry_raft::ElectionState;
use elected_cluster::{Safety, elected};

/// The leader is lost, and of the two that are left one lacks `entries` of the other's
/// log. They elect, and commit within 20 s, for one entry and for many.
#[test]
fn two_voters_whose_logs_differ_elect_a_leader_that_commits() {
    for entries in [1, 2, 50] {
        for seed in 1..=10 {
            let mut safety = Safety::new(&[0, 1, 2]);
            let (mut cluster, leader) = elected(seed, &mut safety);
            let [with, behind] = [(leader + 1) % 3, (leader + 2) % 3];
            // Every floor of the first election is cleared, so that each has its vote.
            let first = cluster.offer(b"held by all").expect("the leader appends");
            safety.run_until(&mut cluster, 30_000, "all three vote", |cluster| {
                (0..3).all(|id| {
                    cluster.commit_position(id) >= Some(first)
                        && cluster.member(id).expect("a member").vote_floor() == -1
                })
            });
            cluster.halt(behind);
            let mut end = 0;
            for _ in 0..entries {
                end = cluster.offer(b"held by two").expect("the leader appends");
            }
            // The one that will lead holds them all and has not been told that the last is
            // committed, as a follower under load never has.
            safety.run_until(&mut cluster, 2_000, "it holds them", |cluster| {
                cluster.append_position(with) >= Some(end)
            });
            assert!(cluster.commit_position(with) < Some(end));
            cluster.halt(leader);
            // Started again and not resumed: nothing of the lost leader's log reaches it.
            safety.restart(&mut cluster, behind);
            assert!(cluster.append_position(behind) < Some(end));
            let last = std::cell::RefCell::new(String::new());
            let ms = std::cell::Cell::new(0);
            safety.run_until(&mut cluster, 90_000, "the two close", |cluster| {
                ms.set(ms.get() + 1);
                let now = format!("{:?}", [with, behind].map(|id| (id, cluster.role(id), cluster.election_state(id), cluster.append_position(id), cluster.commit_position(id))));
                if now != *last.borrow() { println!("e{entries} s{seed} {} {now}", ms.get()); *last.borrow_mut() = now; }
                [with, behind]
                    .iter()
                    .all(|&id| cluster.election_state(id) == Some(ElectionState::Closed))
                    && cluster.leader().is_some_and(|id| id != leader)
            });
            let after = cluster.offer(b"after").expect("the new leader appends");
            safety.run_until(&mut cluster, 2_000, "the two commit", |cluster| {
                [with, behind]
                    .iter()
                    .all(|&id| cluster.commit_position(id) >= Some(after))
            });
        }
    }
}
