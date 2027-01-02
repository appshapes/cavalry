//! The member with the longest log is back a moment before the others begin to vote,
//! and one leads (`spec/cluster.md`, "Roles and the election", state 1; ADR 0238; work
//! items 850 and 943).
//!
//! A leader appends an entry that reaches nobody and is killed. The others elect. Just
//! before the first of them stands, the killed member starts again on its log
//! directory. Nobody else can win, since it votes against each candidate whose log is
//! behind its own, and one vote against loses a ballot (ADR 0105). So it has to stand
//! itself, and it has just started, so for that it has to hear every other voter. The
//! voters that voted for the candidate send no report while they wait for it, so the
//! candidate that cannot win has to leave them the time to stop waiting.

mod elected_cluster;

use cavalry_raft::memory::Cluster;
use cavalry_raft::{ElectionState, Role};
use elected_cluster::{Safety, holds, settled};

/// An entry every member holds, which the cluster committed.
const COMMITTED: &[u8] = b"on every member";

/// An entry the killed leader alone holds.
const ALONE: &[u8] = b"on the killed leader alone";

/// How long a message takes at most, in each round of cases.
const DELAYS_MS: [u64; 2] = [20, 200];

/// How long before the first candidacy the killed member is back.
const BEFORE_MS: [u64; 7] = [1, 5, 10, 50, 110, 200, 400];

/// The longest time without a leader that passes: the bound of work item 943, 30 s,
/// which is under the startup canvass timeout, 60 s.
const LIMIT_MS: u64 = 30_000;

/// The same where one more voter is stopped. The member that is back has just started and
/// does not hear every voter, so it stands on a quorum's reports only after the startup
/// canvass timeout: the bound of work item 943 where a member was just started.
const LIMIT_WITH_ONE_STOPPED_MS: u64 = 90_000;

/// The cluster after its leader was killed holding the longest log, run on for `run_ms`,
/// or without it until another member stands. Returns the killed member, and how long
/// the others ran.
fn leader_killed(
    ids: &[i32],
    seed: u64,
    delay_ms: u64,
    run_ms: Option<u64>,
) -> (Safety, Cluster, i32, u64) {
    let mut safety = Safety::new(ids);
    let mut cluster = Cluster::with_election(ids, seed).expect("the members");
    cluster.set_delivery(0, delay_ms);
    safety.run_until(&mut cluster, 30_000, "the first election", |cluster| {
        settled(cluster, ids)
            && ids
                .iter()
                .all(|&id| cluster.member(id).expect("a member").vote_floor() == -1)
    });
    let killed = cluster.leader().expect("a leader");
    let end = cluster.offer(COMMITTED).expect("the leader appends");
    safety.run_until(&mut cluster, 2_000, "every member commits", |cluster| {
        ids.iter()
            .all(|&id| cluster.commit_position(id) >= Some(end))
    });
    for &id in ids.iter().filter(|&&id| id != killed) {
        cluster.cut_between(killed, id);
    }
    cluster.offer(ALONE).expect("the leader appends");
    safety.run(&mut cluster, 5);
    cluster.halt(killed);
    let stands = |cluster: &Cluster| {
        ids.iter()
            .any(|&id| id != killed && cluster.role(id) == Some(Role::Candidate))
    };
    let ran = match run_ms {
        Some(ms) => {
            safety.run(&mut cluster, ms);
            ms
        }
        None => safety.run_until(&mut cluster, 30_000, "another stands", stands),
    };
    // The state this test is about: without it, a green run would say nothing.
    for &id in ids.iter().filter(|&&id| id != killed) {
        assert!(
            cluster.append_position(killed) > cluster.append_position(id),
            "seed {seed}: member {killed} holds the longest log"
        );
        assert!(!holds(&cluster.log(id), ALONE));
    }
    (safety, cluster, killed, ran)
}

/// Runs each seed at each moment, and returns the cases with no leader in time. With
/// `one_stopped` one more voter stops as the killed one is back.
fn cases_without_a_leader(ids: &[i32], delay_ms: u64, one_stopped: bool) -> Vec<String> {
    let mut late = Vec::new();
    let mut slowest = 0;
    let mut waited = 0;
    let limit_ms = if one_stopped {
        LIMIT_WITH_ONE_STOPPED_MS
    } else {
        LIMIT_MS
    };
    for seed in 1..=10 {
        let first_stands = leader_killed(ids, seed, delay_ms, None).3;
        for before in BEFORE_MS {
            let back = first_stands.saturating_sub(before);
            let (mut safety, mut cluster, killed, _) =
                leader_killed(ids, seed, delay_ms, Some(back));
            for &id in ids.iter().filter(|&&id| id != killed) {
                cluster.heal_between(killed, id);
            }
            safety.restart(&mut cluster, killed);
            if one_stopped {
                let other = ids.iter().copied().find(|&id| id != killed);
                let other = other.expect("another voter");
                cluster.halt(other);
                safety.run(&mut cluster, 20_000);
                if cluster.leader().is_none() {
                    waited += 1;
                }
                safety.restart(&mut cluster, other);
            }
            let mut took = 0;
            while took < limit_ms && !settled(&cluster, ids) {
                safety.run(&mut cluster, 1);
                took += 1;
            }
            if !settled(&cluster, ids) {
                let states: Vec<Option<ElectionState>> =
                    ids.iter().map(|&id| cluster.election_state(id)).collect();
                late.push(format!(
                    "seed {seed}, back {before} ms before: member {killed} holds the \
                     longest log, and the members are in {states:?}"
                ));
                continue;
            }
            slowest = slowest.max(took);
            let end = cluster.offer(b"after").expect("the leader appends");
            safety.run_until(&mut cluster, 2_000, "it commits again", |cluster| {
                ids.iter()
                    .all(|&id| cluster.commit_position(id) >= Some(end))
            });
            for &id in ids {
                assert!(holds(&cluster.log(id), COMMITTED), "a committed entry");
            }
        }
    }
    println!("had no leader after 20 s with one stopped: {waited}");
    println!(
        "{} voters, messages up to {delay_ms} ms, one more stopped: {one_stopped}: {} of {} cases with no leader in {limit_ms} ms, the slowest of the \
         others {slowest} ms",
        ids.len(),
        late.len(),
        10 * BEFORE_MS.len()
    );
    late
}

#[test]
fn three_voters_elect_when_the_longest_log_is_back_before_the_first_ballot() {
    let late = DELAYS_MS.map(|delay_ms| cases_without_a_leader(&[0, 1, 2], delay_ms, false));
    let late = late.concat();
    assert!(late.is_empty(), "{}", late.join("\n"));
}

#[test]
fn five_voters_elect_when_the_longest_log_is_back_before_the_first_ballot() {
    let late = DELAYS_MS.map(|delay_ms| cases_without_a_leader(&[0, 1, 2, 3, 4], delay_ms, false));
    let late = late.concat();
    assert!(late.is_empty(), "{}", late.join("\n"));
}

#[test]
fn a_quorum_elects_when_the_longest_log_is_back_and_one_more_voter_stops() {
    let three = cases_without_a_leader(&[0, 1, 2], 20, true);
    let five = cases_without_a_leader(&[0, 1, 2, 3, 4], 20, true);
    let late = [three, five].concat();
    assert!(late.is_empty(), "{}", late.join("\n"));
}

#[test]
#[ignore = "reads one case"]
fn zz_read_the_red_case() {
    let all = [0, 1, 2];
    let first_stands = leader_killed(&all, 7, 20, None).3;
    let back = first_stands.saturating_sub(110);
    let (mut safety, mut cluster, killed, _) = leader_killed(&all, 7, 20, Some(back));
    for &id in all.iter().filter(|&&id| id != killed) {
        cluster.heal_between(killed, id);
    }
    safety.restart(&mut cluster, killed);
    let other = all.iter().copied().find(|&id| id != killed).expect("one");
    cluster.halt(other);
    println!("killed {killed}, also stopped {other}");
    let mut before = String::new();
    for ms in 0..400_000 {
        let now: Vec<String> = all
            .iter()
            .filter(|&&id| id != other)
            .map(|&id| {
                let m = cluster.member(id).expect("a member");
                format!(
                    "{id}: {:?} {:?} term {} log {:?} floor {}",
                    m.role(),
                    m.election_state(),
                    m.leadership_term_id(),
                    cluster.append_position(id),
                    m.vote_floor()
                )
            })
            .collect();
        let now = now.join(" | ");
        if now != before && !(4_000..58_000).contains(&ms) && ms < 75_000 || ms % 50_000 == 0 {
            println!("{ms}: {now}");
        }
        before = now;
        if settled(
            &cluster,
            &all.iter()
                .copied()
                .filter(|&id| id != other)
                .collect::<Vec<_>>(),
        ) {
            println!("settled at {ms}");
            return;
        }
        safety.run(&mut cluster, 1);
    }
}
