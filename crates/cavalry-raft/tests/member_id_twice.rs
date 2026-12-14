//! A member id that two hosts run, in memory (`spec/cluster.md`, "Members and
//! streams"; work item 470). Two hosts can both bind a member's endpoints only when
//! each holds the address its endpoints resolve to: a name that each resolves to
//! itself, or an address that moves from one to the other (`tests/member_id_hosts.rs`
//! holds the refusals). [`Cluster::start_twin`] starts the second run, and
//! [`Cluster::move_address`] moves the address, as such an address moves.
//!
//! What its peers do with two runs, held here. A peer sends to the member id at the
//! one address its endpoints resolve to, so only the run there takes a leader,
//! follows, acknowledges and receives a vote. The other run hears nothing, so it
//! canvasses and never stands; what it sends is still read, as the member id's. And a
//! leader counts the acknowledgements of whichever run the address reaches as the
//! member id's, so an entry can be committed on one run's log that the other run's
//! lacks. When the address moves back, to a run whose log ends below such an entry,
//! and the leader stops, the members elect a leader that lacks it, and the cluster
//! loses an entry it committed. So each member id runs on one host and one log
//! directory at a time: an operator's rule in this version, which no member checks
//! (`spec/cluster.md`, "A member's start"; ADR 0173). The last test holds what
//! breaking it costs.

mod elected_cluster;

use cavalry_raft::ElectionState;
use cavalry_raft::memory::Cluster;
use elected_cluster::{Safety, elected, holds};

/// Steps until `done`, for at most `limit_ms`, with no check of the cluster's safety:
/// the check knows each member id by one run.
fn run_until(cluster: &mut Cluster, limit_ms: u64, what: &str, done: impl Fn(&Cluster) -> bool) {
    for _ in 0..limit_ms {
        if done(cluster) {
            return;
        }
        cluster.step();
    }
    assert!(done(cluster), "{what}: not within {limit_ms} ms");
}

/// A cluster of three that elected and holds ten entries, its leader, and a member that
/// follows it.
fn cluster_with_entries(seed: u64) -> (Cluster, i32, i32) {
    let ids = [0, 1, 2];
    let mut safety = Safety::new(&ids);
    let (mut cluster, leader) = elected(seed, &mut safety);
    for entry in 0..10u32 {
        cluster
            .offer(&entry.to_le_bytes())
            .expect("the leader takes an entry");
        safety.run(&mut cluster, 1);
    }
    safety.run(&mut cluster, 1_000);
    let member = ids
        .into_iter()
        .find(|&id| id != leader)
        .expect("a follower");
    (cluster, leader, member)
}

/// A second run of a follower's member id, on a host that does not hold the address,
/// hears nothing. It canvasses and never stands, since a member stands only once it
/// has heard its peers: it takes no leader, raises no term and receives no entry. The
/// cluster keeps its leader and its term, and the first run, whose address it is,
/// follows on.
#[test]
fn a_run_without_its_member_ids_address_hears_nothing_and_canvasses_on() {
    let (mut cluster, leader, member) = cluster_with_entries(7);
    let term = cluster
        .member(leader)
        .expect("a member")
        .leadership_term_id();
    let twin = cluster.start_twin(member).expect("a second run");
    cluster.run_ms(120_000);
    let second = cluster.member(twin).expect("the second run");
    assert_eq!(second.election_state(), ElectionState::Canvass);
    assert_eq!(second.leadership_term_id(), -1);
    assert_eq!(
        cluster.append_position(twin),
        Some(0),
        "it received nothing"
    );
    assert_eq!(cluster.counts(twin).expect("the second run").candidacies, 0);
    assert_eq!(cluster.leader(), Some(leader));
    let first = cluster.member(member).expect("a member");
    assert_eq!(first.election_state(), ElectionState::Closed);
    assert_eq!(first.leadership_term_id(), term);
}

/// An entry that the cluster committed on a second run's acknowledgement, and where.
struct Committed {
    cluster: Cluster,
    leader: i32,
    /// The member id, and the name of its first run.
    member: i32,
    twin: i32,
    third: i32,
    /// Where the first run's log ends, below the entry.
    held: i64,
}

/// The entry that [`committed_on_the_second_run`] commits.
const ENTRY: &[u8] = b"an entry the first run never holds";

/// Starts a second run of a follower's member id on an empty log directory and moves
/// the member id's address to it. The second run takes the leader, with a floor
/// since its log is empty (ADR 0145), catches up and clears it. Then the third member
/// stops hearing the leader, and the leader commits [`ENTRY`] on its own
/// acknowledgement and the member id's, which is the second run's.
fn committed_on_the_second_run(seed: u64) -> Committed {
    let (mut cluster, _, member) = cluster_with_entries(seed);
    let held = cluster.append_position(member).expect("a member");
    let twin = cluster.start_twin(member).expect("a second run");
    cluster.move_address(twin);
    run_until(
        &mut cluster,
        30_000,
        "the second run follows and clears its floor",
        |cluster| {
            let second = cluster.member(twin).expect("the second run");
            cluster.append_position(twin) >= Some(held)
                && second.vote_floor() == -1
                && second.election_state() == ElectionState::Closed
        },
    );
    assert!(
        cluster
            .counts(twin)
            .expect("the second run")
            .vote_floors_cleared
            >= 1,
        "it took a floor and cleared it"
    );

    let leader = cluster.leader().expect("a leader");
    assert_ne!(leader, twin);
    let third = [0, 1, 2]
        .into_iter()
        .find(|&id| id != leader && id != member)
        .expect("a third member");
    cluster.cut_between(leader, third);
    let end = cluster.offer(ENTRY).expect("the leader takes the entry");
    run_until(&mut cluster, 10_000, "the entry is committed", |cluster| {
        cluster
            .commit_position(leader)
            .is_some_and(|commit| commit >= end)
    });
    Committed {
        cluster,
        leader,
        member,
        twin,
        third,
        held,
    }
}

/// Once the address is the second run's, the second run is the member id to its
/// peers: it takes the leader, with a floor since its log is empty (ADR 0145), catches
/// up, and its acknowledgements count toward a commit; and the first run, which no
/// longer holds the address, hears nothing, while its log stays where it was. So an
/// entry is committed on the second run's log that the first run's lacks.
#[test]
fn a_leader_counts_the_acknowledgements_of_the_run_the_address_reaches() {
    let Committed {
        cluster,
        member,
        twin,
        third,
        held,
        ..
    } = committed_on_the_second_run(11);
    assert!(holds(&cluster.log(twin), ENTRY));
    assert!(!holds(&cluster.log(member), ENTRY));
    assert!(!holds(&cluster.log(third), ENTRY));
    assert_eq!(cluster.append_position(member), Some(held));
}

/// What the operator's rule holds (`spec/cluster.md`, "A member's start"; ADR 0173).
/// After the commit above, the address moves back to the first run, whose log ends
/// below the entry: a first run left running, or one started again on its own log
/// directory, which holds a log and so takes no floor and votes as any member does.
/// Then the leader's host is gone. The first run and the third member, neither of
/// which holds the entry, are a quorum, and the leader they elect lacks an entry the
/// cluster committed: the cluster has lost it (invariant 1). No member checks the rule
/// in this version, and no run counts a floor answer it ignored, so no counter names
/// the loss. This test holds the loss; the check that follows the beta turns it
/// round, to a cluster that keeps the entry.
#[test]
fn an_address_moved_back_to_a_run_whose_log_lacks_a_committed_entry_loses_the_entry() {
    for seed in [7, 11, 13] {
        for started_again in [false, true] {
            let Committed {
                mut cluster,
                leader,
                member,
                twin,
                third,
                held,
            } = committed_on_the_second_run(seed);
            cluster.move_address(member);
            if started_again {
                cluster.restart(member);
            }
            // The leader's host is gone: its process and its driver, which would
            // otherwise still send the first run the log the leader appended.
            cluster.cut(leader);
            cluster.halt(leader);
            let case = format!("seed {seed}, the first run started again: {started_again}");
            run_until(&mut cluster, 30_000, &case, |cluster| {
                cluster.leader().is_some_and(|next| next != leader)
            });
            let next = cluster.leader().expect("a leader");
            assert!(next == member || next == third, "{case}: leader {next}");
            assert!(
                !holds(&cluster.log(next), ENTRY),
                "{case}: the leader elected after holds the entry"
            );
            assert!(
                cluster.append_position(member) >= Some(held),
                "{case}: the first run kept its log"
            );
            // No counter names the loss: the first run holds no vote floor and asks no
            // floor answer, and the second run was answered with its own session.
            for run in [member, twin, third] {
                let counts = cluster.counts(run).expect("a run");
                assert_eq!(
                    counts.floor_answers_ignored, 0,
                    "{case}: run {run} counted an ignored floor answer"
                );
            }
        }
    }
}
