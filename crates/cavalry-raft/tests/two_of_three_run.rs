//! Two of three voters run and reach each other, and the cluster commits nothing until
//! the third is back (`spec/cluster.md`, "A member that lost its log"; ADR 0145). Before
//! work item 808 `cavalry doctor` said that fewer than a quorum ran. Each member without
//! a leader now names the voter that is stopped, by `cluster.voters_silent`, and no
//! other: never a leader that runs (ADR 0201).

mod elected_cluster;

use cavalry_raft::memory::Cluster;
use elected_cluster::{Safety, elected, settled};

const IDS: [i32; 3] = [0, 1, 2];

fn show(cluster: &Cluster, when: &str) {
    for id in IDS {
        let member = cluster.member(id).expect("a member");
        println!(
            "{when}: member {id} {:?} {:?}, term {}, append {}, vote floor {}, unheard {}, {:?}",
            member.role(),
            member.election_state(),
            member.leadership_term_id(),
            member.append_position(),
            member.vote_floor(),
            member.voters_unheard(),
            member.counts()
        );
    }
}

/// Runs 120 s in which `stopped` is halted, and holds that nobody leads in the last 90
/// of them; then it runs again, and the three settle. Returns how long that took.
fn nobody_leads_until_back(cluster: &mut Cluster, safety: &mut Safety, stopped: i32) -> u64 {
    safety.run(cluster, 30_000);
    for _ in 0..90_000 {
        safety.run(cluster, 1);
        assert_eq!(cluster.leader(), None);
    }
    show(cluster, "after 120 s with two of three running");
    for id in IDS.into_iter().filter(|&id| id != stopped) {
        assert_eq!(
            cluster.member(id).expect("a member").voters_silent(),
            1 << stopped
        );
    }
    cluster.resume(stopped);
    let took = safety.run_until(cluster, 120_000, "the three settle", |cluster| {
        settled(cluster, &IDS)
    });
    show(cluster, "settled");
    took
}

/// The member is down for 20 s before it starts on its new directory: the leader has
/// lost its quorum by then, and nobody leads until the third is back.
#[test]
fn a_member_on_a_new_log_directory_after_20_s_while_another_voter_is_stopped() {
    for seed in 1..=5 {
        let mut safety = Safety::new(&IDS);
        let (mut cluster, kept) = elected(seed, &mut safety);
        cluster.offer(b"one").expect("the leader appends");
        safety.run(&mut cluster, 1_000);
        let [new, stopped] = [(kept + 1) % 3, (kept + 2) % 3];
        cluster.halt(stopped);
        cluster.halt(new);
        safety.run(&mut cluster, 20_000);
        safety.wipe(&mut cluster, new);
        let took = nobody_leads_until_back(&mut cluster, &mut safety, stopped);
        println!(
            "new directory after 20 s, seed {seed}: a leader {took} ms after the third is back"
        );
    }
}

/// The member starts on its new directory at once: the leader hears its canvass
/// positions, keeps its quorum by them and leads on, and commits nothing it appends.
#[test]
fn a_member_on_a_new_log_directory_at_once_while_another_voter_is_stopped() {
    for seed in 1..=5 {
        let mut safety = Safety::new(&IDS);
        let (mut cluster, kept) = elected(seed, &mut safety);
        cluster.offer(b"one").expect("the leader appends");
        safety.run(&mut cluster, 1_000);
        let [new, stopped] = [(kept + 1) % 3, (kept + 2) % 3];
        cluster.halt(stopped);
        safety.wipe(&mut cluster, new);
        safety.run(&mut cluster, 1_000);
        let before = cluster.commit_position(kept);
        let end = cluster.offer(b"two").expect("the leader appends");
        safety.run(&mut cluster, 120_000);
        show(&cluster, "at once, after 120 s");
        assert_eq!(cluster.leader(), Some(kept));
        // The new member has no report of either, and does not name the leader.
        let member = cluster.member(new).expect("a member");
        assert_eq!(member.voters_unheard(), 2);
        assert_eq!(member.voters_silent(), 1 << stopped);
        assert_eq!(cluster.commit_position(kept), before);
        assert!(before < Some(end));
        cluster.resume(stopped);
        let took = safety.run_until(&mut cluster, 120_000, "it commits", |cluster| {
            settled(cluster, &IDS) && cluster.commit_position(kept) >= Some(end)
        });
        println!("new directory at once, seed {seed}: commits {took} ms after the third is back");
    }
}

#[test]
fn a_member_with_a_vote_floor_while_another_voter_is_stopped_and_the_leader_started_again() {
    for seed in 1..=5 {
        let mut safety = Safety::new(&IDS);
        let (mut cluster, kept) = elected(seed, &mut safety);
        for i in 0..200u32 {
            cluster.offer(&i.to_le_bytes()).expect("the leader appends");
            safety.run(&mut cluster, 1);
        }
        safety.run(&mut cluster, 1_000);
        let [new, stopped] = [(kept + 1) % 3, (kept + 2) % 3];
        safety.wipe(&mut cluster, new);
        safety.run_until(&mut cluster, 60_000, "it takes the leader", |cluster| {
            cluster.member(new).expect("a member").vote_floor() >= 0
        });
        cluster.halt(stopped);
        safety.restart(&mut cluster, kept);
        let took = nobody_leads_until_back(&mut cluster, &mut safety, stopped);
        println!("vote floor, seed {seed}: a leader {took} ms after the third is back");
    }
}
