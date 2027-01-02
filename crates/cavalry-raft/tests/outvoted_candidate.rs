//! A candidate that a voter with a longer log voted against lets the others be heard
//! (`spec/cluster.md`, "Roles and the election", state 1; ADR 0238; work item 943).
//!
//! A leader is cut off while it holds entries that no other voter holds, and is heard
//! again as the others elect. It votes against each of them, as it must, and it can win
//! only once it has heard a quorum. Before this rule the candidate it had voted against
//! stood again within half a second, and the voters that waited for that candidate never
//! canvassed: in a cluster of five nobody led again, with every member running and no log
//! lost. Work item 913's search found it.
//!
//! `OUTVOTED_FROM` and `OUTVOTED_COUNT` name other seeds.

use cavalry_raft::ElectionState;
use cavalry_raft::memory::Cluster;

fn setting(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .map_or(default, |value| value.parse().expect("a whole number"))
}

fn settled(c: &Cluster, ids: &[i32]) -> bool {
    c.leader().is_some_and(|leader| {
        ids.iter().all(|&id| {
            let member = c.member(id).expect("a member");
            member.election_state() == ElectionState::Closed && member.leader_member_id() == leader
        })
    })
}

/// A leader of `count` voters is cut off with `tail` entries that it alone holds, and is
/// heard again `after` ms later. From the cut on, each message between two members takes
/// up to `delay` ms more, drawn for each. Returns how long the cluster then took until all
/// follow one leader, in ms, `None` for more than a minute.
fn heard_again(seed: u64, count: i32, tail: u32, delay: u64, after: u64) -> Option<i64> {
    let ids: Vec<i32> = (0..count).collect();
    let mut c = Cluster::with_election(&ids, seed).expect("the voters");
    for _ in 0..10_000 {
        c.step();
        if settled(&c, &ids) {
            break;
        }
    }
    c.offer(b"early").expect("a leader");
    c.run_ms(1_000);
    let leader = c.leader().expect("a leader");
    if delay > 0 {
        assert_eq!(c.set_delivery(0, delay), delay);
    }
    c.cut(leader);
    for n in 0..tail {
        c.offer(format!("tail {n}").as_bytes()).expect("room");
    }
    c.run_ms(after);
    c.heal(leader);
    let from = c.time_ms();
    for _ in 0..60_000 {
        c.step();
        if settled(&c, &ids) {
            return Some(c.time_ms() - from);
        }
    }
    None
}

#[test]
fn a_cluster_elects_when_a_leader_with_a_longer_log_is_heard_again() {
    let from = setting("OUTVOTED_FROM", 1);
    let count = setting("OUTVOTED_COUNT", 300);
    // A request that arrives late begins its voter's wait late: the last two cases. A
    // message as late as the election timeout is another matter, with or without the rule:
    // a vote then misses its ballot.
    for (voters, tail, delay) in [(5, 3, 0), (5, 0, 0), (3, 3, 0), (5, 3, 50), (5, 3, 500)] {
        let (mut none, mut took) = (Vec::new(), Vec::new());
        for seed in from..from + count {
            // The others begin to elect 10 s, the leader heartbeat timeout, after the last
            // word of their leader.
            let after = 9_800 + seed % 1_500;
            match heard_again(seed, voters, tail, delay, after) {
                Some(ms) => took.push(ms),
                None => none.push((seed, after)),
            }
        }
        took.sort_unstable();
        println!(
            "{voters} voters, {tail} entries at the leader alone, up to {delay} ms late: \
             {} of {count} elect nobody, the others settle in {:?} ms at the most",
            none.len(),
            took.last()
        );
        assert!(none.is_empty(), "(seed, ms cut off): {none:?}");
        // The bound of work item 943.
        assert!(took.last().is_some_and(|&ms| ms <= 30_000), "{took:?}");
    }
}
