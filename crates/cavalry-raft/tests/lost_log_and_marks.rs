//! A voter loses its log directory while a standby's mark is changed, so that the members
//! run on two members strings (`spec/cluster.md`, "Changing a standby's mark", rule 3;
//! ADR 0229). A voter whose log is empty waits for the voters of its own string, so the
//! string it is started with says whose log it waits for. No message carries a string and
//! no member checks it: the rule is the operator's, and
//! `docs/how-to/promote-a-standby.md` has the steps.
//!
//! Members in memory, no message late and one log lost. The cases that start a member
//! against the rule show what the rule is for: a committed entry is written over, or the
//! member waits for a voter that never comes.

mod elected_cluster;

use cavalry_raft::memory::Cluster;
use cavalry_raft::{ElectionState, Role};
use elected_cluster::{holds, settled};

/// The seeds of each test.
const SEEDS: std::ops::RangeInclusive<u64> = 1..=8;

/// What the leader commits before the loss.
const KEPT: &[u8] = b"kept 000";

/// Runs until `ready`, at most `milliseconds`, and says whether it was.
fn until(cluster: &mut Cluster, milliseconds: u64, ready: impl Fn(&Cluster) -> bool) -> bool {
    for _ in 0..milliseconds {
        if ready(cluster) {
            return true;
        }
        cluster.step();
    }
    ready(cluster)
}

/// Offers `count` entries that begin with `tag`, one a millisecond, and returns where the
/// last ends.
fn offer(cluster: &mut Cluster, tag: &str, count: u32) -> i64 {
    let mut end = -1;
    for i in 0..count {
        let entry = format!("{tag} {i:03}");
        // A leader whose log's window is full refuses an offer until a member took more.
        end = (0..10_000)
            .find_map(|_| {
                let offered = cluster.offer(entry.as_bytes()).ok();
                cluster.step();
                offered
            })
            .expect("the leader appends");
    }
    end
}

/// The member of `ids` that leads with its election closed.
fn leader_of(cluster: &Cluster, ids: &[i32]) -> Option<i32> {
    ids.iter().copied().find(|&id| {
        cluster.role(id) == Some(Role::Leader)
            && cluster.election_state(id) == Some(ElectionState::Closed)
    })
}

/// Whether member `id` has caught up as the how-to asks: its election closed and no vote
/// floor held.
fn caught_up(cluster: &Cluster, id: i32) -> bool {
    cluster.election_state(id) == Some(ElectionState::Closed)
        && cluster.member(id).expect("a member").vote_floor() < 0
}

/// Starts member `id` with the string that marks `standbys`.
fn start(cluster: &mut Cluster, id: i32, standbys: &[i32]) {
    cluster
        .restart_with(id, standbys)
        .expect("the string has a voter");
}

/// Three voters in the middle of a change that makes one of them a standby.
struct Change {
    cluster: Cluster,
    /// The voter that becomes a standby. It holds what was committed last.
    marked: i32,
    /// The voter that held it too, and lost its log directory. It is stopped.
    lost: i32,
    /// The voter that is behind. It runs with the new string and reaches nobody.
    behind: i32,
}

/// The change, up to the loss. The leader commits an entry with one follower while the
/// other is behind. When `marked_leads` the leader is the voter that becomes a standby,
/// and the follower loses its log; else it is the other way round.
fn change(seed: u64, marked_leads: bool) -> Change {
    let ids = [0, 1, 2];
    let mut cluster = Cluster::with_election(&ids, seed).expect("three members");
    assert!(until(&mut cluster, 5_000, |c| settled(c, &ids)), "{seed}");
    offer(&mut cluster, "early", 10);
    cluster.run_ms(1_000);
    let leader = cluster.leader().expect("a leader");
    let others: Vec<i32> = ids.iter().copied().filter(|&id| id != leader).collect();
    let (follower, behind) = (others[0], others[1]);
    let (marked, lost) = if marked_leads {
        (leader, follower)
    } else {
        (follower, leader)
    };
    start(&mut cluster, behind, &[marked]);
    assert!(until(&mut cluster, 30_000, |c| settled(c, &ids)), "{seed}");
    if !marked_leads {
        start(&mut cluster, marked, &[marked]);
        assert!(until(&mut cluster, 30_000, |c| settled(c, &ids)), "{seed}");
    }
    assert_eq!(cluster.leader(), Some(leader), "seed {seed}: it led on");
    cluster.cut(behind);
    let end = offer(&mut cluster, "kept", 10);
    // With the marked voter a standby by its own string and a voter by the leader's, its
    // report counts at the leader.
    assert!(
        until(&mut cluster, 2_000, |c| c.commit_position(leader)
            >= Some(end)),
        "seed {seed}: committed"
    );
    cluster.run_ms(50);
    cluster.wipe(lost);
    Change {
        cluster,
        marked,
        lost,
        behind,
    }
}

/// What became of the cluster.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    /// A member leads, and its log holds every entry committed before the loss.
    Kept,
    /// A member leads, and other entries stand where committed ones stood.
    WrittenOver,
    /// Nobody was elected in two minutes, twice the startup canvass timeout.
    Waits,
}

/// Runs `cluster` until a member of `ids` leads, has it append, and says what became of
/// the entries committed before.
fn outcome(cluster: &mut Cluster, ids: &[i32]) -> Outcome {
    if !until(cluster, 120_000, |c| leader_of(c, ids).is_some()) {
        return Outcome::Waits;
    }
    // An election can move the lead while the entries are offered: what counts is the log
    // of the member that leads afterwards.
    for i in 0..20 {
        let _ = cluster.offer(format!("other {i:03}").as_bytes());
        cluster.step();
    }
    cluster.run_ms(1_000);
    assert!(
        until(cluster, 120_000, |c| leader_of(c, ids).is_some()),
        "a member leads again"
    );
    let leader = leader_of(cluster, ids).expect("a leader");
    if holds(&cluster.log(leader), KEPT) {
        Outcome::Kept
    } else {
        Outcome::WrittenOver
    }
}

/// The member that becomes a standby stops, and the voter that lost its log starts with
/// the older string or the new one. The voter that is behind reaches it again.
fn marked_stops(seed: u64, marked_leads: bool, older: bool) -> Change {
    let mut change = change(seed, marked_leads);
    let Change {
        marked,
        lost,
        behind,
        ..
    } = change;
    change.cluster.cut(marked);
    let string = if older { vec![] } else { vec![marked] };
    start(&mut change.cluster, lost, &string);
    change.cluster.heal(behind);
    change
}

/// With the older string the voter that lost its log asks the member that becomes a
/// standby, which alone holds what was committed: while that member is stopped nobody is
/// elected. Started again with the older string, it leads, and everything is kept. So it
/// is when the member that becomes a standby led and its follower lost its log, and when
/// the leader lost its own log and the follower becomes the standby.
#[test]
fn with_the_older_string_a_voter_that_lost_its_log_waits_for_the_new_standby() {
    for seed in SEEDS {
        for marked_leads in [true, false] {
            let case = format!("seed {seed}, the new standby led: {marked_leads}");
            let mut change = marked_stops(seed, marked_leads, true);
            let two = [change.lost, change.behind];
            assert_eq!(outcome(&mut change.cluster, &two), Outcome::Waits, "{case}");
            let waiting = change.cluster.member(change.lost).expect("a member");
            assert_eq!(
                waiting.voters_unheard(),
                1,
                "{case}: it waits for one voter"
            );

            change.cluster.heal(change.marked);
            start(&mut change.cluster, change.marked, &[]);
            let all = [0, 1, 2];
            assert_eq!(outcome(&mut change.cluster, &all), Outcome::Kept, "{case}");
        }
    }
}

/// Started with the new string, the voter that lost its log does not ask the member that
/// becomes a standby: it elects the voter that is behind, and committed entries are
/// written over. That is what the exception in rule 3 is for.
#[test]
fn with_the_new_string_a_voter_that_lost_its_log_elects_a_leader_without_committed_entries() {
    for seed in SEEDS {
        for marked_leads in [true, false] {
            let mut change = marked_stops(seed, marked_leads, false);
            let two = [change.lost, change.behind];
            assert_eq!(
                outcome(&mut change.cluster, &two),
                Outcome::WrittenOver,
                "seed {seed}, the new standby led: {marked_leads}"
            );
        }
    }
}

/// The member that becomes a standby comes back with the new string: a standby by its own
/// string, it holds the committed entries and cannot lead with them, and nobody else is
/// elected. Started once more with the older string, it leads and everything is kept. So
/// the how-to has it started with the older string as well when no leader is elected.
#[test]
fn a_new_standby_that_alone_holds_the_entries_leads_only_with_the_older_string() {
    let all = [0, 1, 2];
    for seed in SEEDS {
        for marked_leads in [true, false] {
            let case = format!("seed {seed}, the new standby led: {marked_leads}");
            let mut change = marked_stops(seed, marked_leads, true);
            let marked = change.marked;
            change.cluster.run_ms(20_000);
            change.cluster.heal(marked);
            start(&mut change.cluster, marked, &[marked]);
            assert_eq!(outcome(&mut change.cluster, &all), Outcome::Waits, "{case}");
            start(&mut change.cluster, marked, &[]);
            assert_eq!(outcome(&mut change.cluster, &all), Outcome::Kept, "{case}");
        }
    }
}

/// When the voter that lost its log goes from the older string to the new one decides.
/// Once its election is closed and it holds no vote floor, its log holds what was
/// committed, and the leader can stop. Once it has only taken the leader, and still
/// catches up with its floor held, it asks the voters of the new string again, among
/// whom the old leader is not, and committed entries are written over.
#[test]
fn a_voter_goes_back_to_the_new_string_only_once_it_has_caught_up() {
    let ids = [0, 1, 2];
    for seed in SEEDS {
        for waits in [true, false] {
            let case = format!("seed {seed}, it waits until it has caught up: {waits}");
            let mut cluster = Cluster::with_election(&ids, seed).expect("three members");
            assert!(until(&mut cluster, 5_000, |c| settled(c, &ids)), "{case}");
            offer(&mut cluster, "early", 400);
            cluster.run_ms(1_000);
            let leader = cluster.leader().expect("a leader");
            let others: Vec<i32> = ids.iter().copied().filter(|&id| id != leader).collect();
            let (lost, behind) = (others[0], others[1]);
            start(&mut cluster, behind, &[leader]);
            assert!(until(&mut cluster, 30_000, |c| settled(c, &ids)), "{case}");
            assert_eq!(cluster.leader(), Some(leader), "{case}");
            // The leader and the voter that falls behind part; both reach the third.
            cluster.cut_between(leader, behind);
            let end = offer(&mut cluster, "kept", 10);
            let committed = |c: &Cluster| c.commit_position(leader) >= Some(end);
            assert!(until(&mut cluster, 2_000, committed), "{case}");
            cluster.set_replay_rate(1);
            cluster.wipe(lost);
            start(&mut cluster, lost, &[]);
            let ready = |c: &Cluster| {
                if waits {
                    caught_up(c, lost)
                } else {
                    c.member(lost).expect("a member").vote_floor() >= 0
                        && c.append_position(lost) > Some(0)
                }
            };
            assert!(until(&mut cluster, 9_000, ready), "{case}");
            start(&mut cluster, lost, &[leader]);
            cluster.cut(leader);
            let expected = if waits {
                Outcome::Kept
            } else {
                Outcome::WrittenOver
            };
            assert_eq!(outcome(&mut cluster, &others), expected, "{case}");
        }
    }
}

/// The first change of "Replace a lost voter": the voter that becomes a standby is gone
/// for good. A second voter loses its log. With the new string it asks the leader alone
/// and follows it with everything committed. With the older one it waits for the voter
/// that is gone.
#[test]
fn a_voter_that_lost_its_log_starts_with_the_new_string_when_the_new_standby_is_gone() {
    let ids = [0, 1, 2];
    for seed in SEEDS {
        for older in [false, true] {
            let case = format!("seed {seed}, the older string: {older}");
            let mut cluster = Cluster::with_election(&ids, seed).expect("three members");
            assert!(until(&mut cluster, 5_000, |c| settled(c, &ids)), "{case}");
            let leader = cluster.leader().expect("a leader");
            let others: Vec<i32> = ids.iter().copied().filter(|&id| id != leader).collect();
            let (lost, gone) = (others[0], others[1]);
            cluster.cut(gone);
            offer(&mut cluster, "kept", 10);
            cluster.run_ms(500);
            cluster.wipe(lost);
            let string = if older { vec![] } else { vec![gone] };
            start(&mut cluster, lost, &string);
            let follows = until(&mut cluster, 120_000, |c| caught_up(c, lost));
            assert_eq!(follows, !older, "{case}");
            assert_eq!(holds(&cluster.log(lost), KEPT), !older, "{case}");
        }
    }
}

/// A promotion, the older string naming voters 0 and 1 and the new one member 2 as well.
/// The promoted member leads and commits with one of the two, which then loses its log.
/// With the new string that voter waits for the promoted member, which alone holds the
/// entries, and they are kept. With the older one it does not ask it, and elects the
/// voter that is behind: the entries are written over.
#[test]
fn a_voter_that_lost_its_log_in_a_promotion_starts_with_the_new_string() {
    let ids = [0, 1, 2];
    for seed in SEEDS {
        for older in [false, true] {
            let case = format!("seed {seed}, the older string: {older}");
            let mut cluster = Cluster::with_standbys(&ids, &[2], seed).expect("three members");
            assert!(until(&mut cluster, 5_000, |c| settled(c, &ids)), "{case}");
            offer(&mut cluster, "early", 10);
            cluster.run_ms(1_000);
            start(&mut cluster, 2, &[]);
            assert!(until(&mut cluster, 30_000, |c| settled(c, &ids)), "{case}");
            let first = cluster.leader().expect("a leader");
            let lost = 1 - first;
            start(&mut cluster, first, &[]);
            cluster.cut(first);
            let promoted_leads =
                |c: &Cluster| leader_of(c, &[2]).is_some() && settled(c, &[2, lost]);
            assert!(until(&mut cluster, 60_000, promoted_leads), "{case}");
            let end = offer(&mut cluster, "kept", 10);
            let committed = |c: &Cluster| c.commit_position(2) >= Some(end);
            assert!(until(&mut cluster, 2_000, committed), "{case}");
            cluster.wipe(lost);
            let string = if older { vec![2] } else { vec![] };
            start(&mut cluster, lost, &string);
            cluster.cut(2);
            cluster.heal(first);
            let two = [first, lost];
            if older {
                assert_eq!(outcome(&mut cluster, &two), Outcome::WrittenOver, "{case}");
            } else {
                assert_eq!(outcome(&mut cluster, &two), Outcome::Waits, "{case}");
                cluster.heal(2);
                cluster.restart(2);
                assert_eq!(outcome(&mut cluster, &ids), Outcome::Kept, "{case}");
            }
        }
    }
}

/// With five voters a third one holds the entry, and both strings name it. The leader
/// becomes a standby and stops, and one of the two followers that hold the entry loses its
/// log. Started with either string, that voter elects nobody without the third one: while
/// the third one is stopped too nobody leads, and once it runs everything is kept.
#[test]
fn with_five_voters_a_third_holder_keeps_the_entry_under_either_string() {
    let ids = [0, 1, 2, 3, 4];
    for seed in SEEDS {
        for older in [false, true] {
            let case = format!("seed {seed}, the older string: {older}");
            let mut cluster = Cluster::with_election(&ids, seed).expect("five members");
            assert!(until(&mut cluster, 5_000, |c| settled(c, &ids)), "{case}");
            offer(&mut cluster, "early", 10);
            cluster.run_ms(1_000);
            let leader = cluster.leader().expect("a leader");
            let others: Vec<i32> = ids.iter().copied().filter(|&id| id != leader).collect();
            let (lost, holder, behind) = (others[0], others[1], [others[2], others[3]]);
            for id in [holder, behind[0], behind[1]] {
                start(&mut cluster, id, &[leader]);
                assert!(until(&mut cluster, 30_000, |c| settled(c, &ids)), "{case}");
            }
            assert_eq!(cluster.leader(), Some(leader), "{case}");
            for id in behind {
                cluster.cut(id);
            }
            let end = offer(&mut cluster, "kept", 10);
            let committed = |c: &Cluster| c.commit_position(leader) >= Some(end);
            assert!(until(&mut cluster, 2_000, committed), "{case}");
            cluster.wipe(lost);
            cluster.cut(leader);
            cluster.cut(holder);
            let string = if older { vec![] } else { vec![leader] };
            start(&mut cluster, lost, &string);
            for id in behind {
                cluster.heal(id);
            }
            let three = [lost, behind[0], behind[1]];
            assert_eq!(outcome(&mut cluster, &three), Outcome::Waits, "{case}");
            cluster.heal(holder);
            if older {
                cluster.heal(leader);
            }
            assert_eq!(outcome(&mut cluster, &ids), Outcome::Kept, "{case}");
        }
    }
}
