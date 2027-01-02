//! The catch-up replay of a leader that was deposed, still on offer when the member it
//! was started for asks another leader (work item 912; `spec/cluster.md`, states 11 and
//! 12), in the in-memory cluster.
//!
//! Five members. The leader of the first term is cut off from three of them and appends
//! entries that nobody else holds. The fifth, which was stopped, starts, asks that
//! leader for the log and stops before the replay reaches it. The leader's module then
//! stands still, and its driver goes on offering the replay. The three elect a leader,
//! which commits entries of its own at the same positions. The fifth starts again within
//! the replay connect timeout, follows the new leader and asks it for the log from the
//! position the old replay begins at. Both replays reach its subscription, and no
//! member has lost a log.

mod elected_cluster;

use cavalry_raft::memory::Cluster;
use cavalry_raft::{ElectionState, Role};
use elected_cluster::{Safety, settled};

const IDS: [i32; 5] = [0, 1, 2, 3, 4];

/// How many entries the deposed leader appends alone. The new leader's log is as long
/// with one fewer, since its term begins with a new leadership term event, which is as
/// long as an entry with a payload of 8 bytes.
const ALONE: usize = 10;

struct Scene {
    cluster: Cluster,
    safety: Safety,
    /// The leader of the first term, the member that catches up, and the other three.
    old: i32,
    late: i32,
    others: Vec<i32>,
    /// Where the first term's committed log ends, which every member holds.
    shared: i64,
}

fn run_until(cluster: &mut Cluster, limit_ms: u64, what: &str, done: impl Fn(&Cluster) -> bool) {
    for _ in 0..limit_ms {
        if done(cluster) {
            return;
        }
        cluster.step();
    }
    assert!(done(cluster), "{what}: not within {limit_ms} ms");
}

fn catchups(cluster: &Cluster, member: i32) -> u64 {
    cluster.counts(member).expect("a member").catchups
}

/// The schedule up to where the three have elected a leader whose log is as long as the
/// deposed one's. The late member is stopped, and the old leader's replay to it has
/// reached nobody.
fn deposed(seed: u64, stays: bool) -> Scene {
    let mut safety = Safety::new(&IDS);
    let mut cluster = Cluster::with_election(&IDS, seed).expect("five members");
    cluster.keep_replays_on_offer(stays);
    safety.run_until(&mut cluster, 5_000, "the first election", |cluster| {
        settled(cluster, &IDS)
    });
    let old = cluster.leader().expect("a leader");
    let late = IDS.into_iter().find(|&id| id != old).expect("a follower");
    let others: Vec<i32> = IDS
        .into_iter()
        .filter(|&id| id != old && id != late)
        .collect();
    let mut shared = 0;
    for _ in 0..5 {
        shared = cluster.offer(b"everyone").expect("taken");
    }
    safety.run_until(&mut cluster, 2_000, "the shared log", |cluster| {
        IDS.iter()
            .all(|&id| cluster.commit_position(id) == Some(shared))
    });

    cluster.halt(late);
    for &other in &others {
        cluster.cut_between(old, other);
    }
    for _ in 0..ALONE {
        cluster.offer(b"old lead").expect("taken");
    }
    safety.run(&mut cluster, 9_000);
    assert_eq!(cluster.role(old), Some(Role::Leader));
    safety.restart(&mut cluster, late);
    let before = catchups(&cluster, old);
    safety.run_until(&mut cluster, 1_000, "the old leader's replay", |cluster| {
        catchups(cluster, old) > before
    });
    cluster.halt(late);
    cluster.stall(old);
    assert_eq!(cluster.append_position(late), Some(shared));

    safety.run_until(&mut cluster, 4_500, "the second election", |cluster| {
        cluster
            .leader()
            .is_some_and(|leader| others.contains(&leader))
            && others.iter().all(|&id| {
                cluster.member(id).expect("a member").election_state() == ElectionState::Closed
            })
    });
    for _ in 1..ALONE {
        cluster.offer(b"new lead").expect("taken");
    }
    let end = cluster.append_position(old);
    let new = cluster.leader().expect("a leader");
    safety.run_until(&mut cluster, 200, "the new leader's entries", |cluster| {
        cluster.commit_position(new) == end
    });
    Scene {
        cluster,
        safety,
        old,
        late,
        others,
        shared,
    }
}

/// The late member's catch-up, and what its log holds at the end of it.
fn caught_up(seed: u64, stays: bool) -> Scene {
    let mut scene = deposed(seed, stays);
    let new = scene.cluster.leader().expect("a leader");
    let late = scene.late;
    scene.safety.restart(&mut scene.cluster, late);
    run_until(&mut scene.cluster, 20_000, "the catch-up", |cluster| {
        let member = cluster.member(late).expect("a member");
        member.election_state() == ElectionState::Closed
            && member.leader_member_id() == new
            && cluster.append_position(late) == cluster.append_position(new)
    });
    scene
}

#[test]
fn a_member_that_catches_up_holds_its_leaders_entries_beside_a_deposed_leaders_replay() {
    for seed in 1..=20 {
        let scene = caught_up(seed, true);
        let new = scene.cluster.leader().expect("a leader");
        assert!(
            scene.cluster.log(scene.late) == scene.cluster.log(new),
            "seed {seed}: member {} follows member {new} and holds other entries above {}: \
             those of member {}, which was deposed: {}",
            scene.late,
            scene.shared,
            scene.old,
            scene.cluster.log(scene.late) == scene.cluster.log(scene.old),
        );
    }
}

/// The control: the old replay ends at the late member's start, and nothing else of the
/// schedule changes.
#[test]
fn a_member_that_catches_up_holds_its_leaders_entries_with_no_other_replay_on_offer() {
    for seed in 1..=20 {
        let scene = caught_up(seed, false);
        let new = scene.cluster.leader().expect("a leader");
        assert!(scene.cluster.log(scene.late) == scene.cluster.log(new));
    }
}

/// What it costs: one more entry, which the new leader commits with the late member and
/// one other. Those two stop, and the late member's log is the longest of the three that
/// run.
#[test]
fn an_entry_committed_beside_a_deposed_leaders_replay_is_not_replaced() {
    for seed in 1..=20 {
        third_term(seed);
    }
}

fn third_term(seed: u64) {
    let mut scene = caught_up(seed, true);
    let cluster = &mut scene.cluster;
    let new = cluster.leader().expect("a leader");
    let (stays, behind) = {
        let mut followers = scene.others.iter().copied().filter(|&id| id != new);
        (
            followers.next().expect("a follower"),
            followers.next().expect("a follower"),
        )
    };
    // Parted from the leader too: what a leader appended before it was halted still
    // reaches a member that runs again.
    cluster.cut_between(new, behind);
    cluster.halt(behind);
    let end = cluster.offer(b"the last").expect("taken");
    run_until(cluster, 1_000, "the last entry's commit", |cluster| {
        cluster.commit_position(scene.late) == Some(end)
    });
    let committed = cluster.log_to(new, end);
    cluster.halt(new);
    cluster.halt(stays);
    cluster.resume(behind);
    cluster.unstall(scene.old);
    for &other in &scene.others {
        cluster.heal_between(scene.old, other);
    }
    run_until(cluster, 60_000, "the third election", |cluster| {
        cluster.leader().is_some_and(|leader| {
            cluster
                .member(leader)
                .expect("a member")
                .leadership_term_id()
                > cluster.member(new).expect("a member").leadership_term_id()
        })
    });
    let leader = cluster.leader().expect("a leader");
    assert!(
        cluster.log(leader).starts_with(&committed),
        "seed {seed}: member {leader} leads and lacks entries that members {new} and {stays} \
         committed with member {}",
        scene.late
    );
}
