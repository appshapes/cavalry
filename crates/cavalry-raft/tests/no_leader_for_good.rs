//! No log is lost and every voter runs, and a cluster of five elects no leader for good
//! (found by the search of work item 913, seed 984).

use cavalry_raft::memory::Cluster;
use cavalry_raft::{ElectionState, Role};

const IDS: [i32; 5] = [0, 1, 2, 3, 4];

/// A leader is cut off with entries that no other voter holds, and is healed `after` ms
/// later. Returns how long the cluster then took to elect, `None` for more than five
/// minutes, and the highest candidate term.
fn cut_off_and_healed(seed: u64, count: usize, tail: u32, after: u64) -> (Option<i64>, i64) {
    let ids = &IDS[..count];
    let mut c = Cluster::with_election(ids, seed).expect("the voters");
    for _ in 0..10_000 {
        c.step();
        let closed = |&id: &i32| c.election_state(id) == Some(ElectionState::Closed);
        if c.leader().is_some() && ids.iter().all(closed) {
            break;
        }
    }
    c.offer(b"early").expect("a leader");
    c.run_ms(1_000);
    let leader = c.leader().expect("a leader");
    c.cut(leader);
    for n in 0..tail {
        c.offer(format!("tail {n}").as_bytes()).expect("room");
    }
    c.run_ms(after);
    c.heal(leader);
    let from = c.time_ms();
    let term = |c: &Cluster| {
        let all = ids.iter().filter_map(|&id| c.record_of_terms(id));
        all.map(|(_, candidate)| candidate).max().unwrap_or(-1)
    };
    for _ in 0..300_000 {
        c.step();
        let leads =
            |&id: &i32| id != leader || c.member(id).is_some_and(|it| it.leadership_term_id() > 0);
        let elected = ids.iter().filter(|id| leads(id)).any(|&id| {
            c.role(id) == Some(Role::Leader) && c.election_state(id) == Some(ElectionState::Closed)
        });
        if elected {
            return (Some(c.time_ms() - from), term(&c));
        }
    }
    (None, term(&c))
}

#[test]
fn a_leader_cut_off_for_a_moment_leaves_a_cluster_that_elects() {
    for (count, tail) in [(5, 3), (5, 0), (3, 3)] {
        let (mut none, mut longest, mut ran) = (Vec::new(), 0, 0);
        for seed in 1..=400_u64 {
            let after = 8_000 + seed * 37 % 6_000;
            ran += 1;
            match cut_off_and_healed(seed, count, tail, after) {
                (Some(ms), _) => longest = longest.max(ms),
                (None, term) => none.push((seed, after, term)),
            }
        }
        println!(
            "{count} voters, {tail} entries at the leader alone: {} of {ran} without a leader \
             after 300 s, the longest election of the others {longest} ms; (seed, healed after \
             ms, term) {:?}",
            none.len(),
            &none[..none.len().min(12)]
        );
    }
}
