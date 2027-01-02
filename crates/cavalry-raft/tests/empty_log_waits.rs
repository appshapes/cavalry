//! A voter whose log is empty waits for every other voter, whatever candidate term it
//! stores (`spec/cluster.md`, "A member that lost its log"; work item 908; ADR 0229;
//! CLAUDE.md, invariant 1). A candidate term says which votes a member cast since it had
//! its log directory, and not whether it lost another one with entries it had
//! acknowledged. Under ADR 0174 a member that stored one waited for nobody, and one lost
//! log was enough to lose what a cluster of three had committed.
//!
//! Members in memory, the check of `elected_cluster` after every step: what a leader
//! committed is never replaced.

mod elected_cluster;

use cavalry_raft::memory::Cluster;
use cavalry_raft::{ElectionState, Role};
use elected_cluster::{Safety, holds, settled};

const IDS: [i32; 3] = [0, 1, 2];

/// The candidate term member `id` stores, −1 for none.
fn stored(cluster: &Cluster, id: i32) -> i64 {
    cluster.record_of_terms(id).expect("a member").1
}

/// Runs for two minutes, twice the startup canvass timeout, and asserts that neither of
/// `two` leads, and that each waits for one voter, in canvass or in a ballot nobody
/// answers.
fn nobody_is_elected(cluster: &mut Cluster, safety: &mut Safety, two: [i32; 2], case: &str) {
    for _ in 0..120 {
        safety.run(cluster, 1_000);
        for id in two {
            assert_ne!(cluster.role(id), Some(Role::Leader), "{case}: member {id}");
        }
    }
    for id in two {
        let member = cluster.member(id).expect("a member");
        assert_eq!(member.voters_unheard(), 1, "{case}: member {id}");
        assert!(cluster.log(id).is_empty(), "{case}: member {id}");
    }
}

/// One log of three is lost. Member `late` voted and then held no byte of the log, `first`
/// led and lost its log directory, and `other` alone holds what the two committed. The two
/// with empty logs hear `other` in an election, and each stores a candidate term. `other`
/// is stopped, and the two are started again on the directories they have. Under ADR 0174
/// they elected a leader between them, in each of 199 seeds tried, and it wrote other
/// entries over the committed ones. Now they wait for `other`, and once it runs it leads.
#[test]
fn two_voters_with_empty_logs_and_a_stored_vote_wait_for_the_one_that_holds_the_log() {
    let mut reached = 0;
    for seed in 1..=8 {
        let case = format!("seed {seed}");
        let mut cluster = Cluster::with_election(&IDS, seed).expect("three members");
        let mut safety = Safety::new(&IDS);
        safety.run_until(&mut cluster, 5_000, "a first leader", |c| {
            c.leader().is_some()
        });
        let first = cluster.leader().expect("a leader");
        // A follower that voted and has recorded nothing is cut off at once.
        let late = IDS
            .into_iter()
            .find(|&id| id != first && cluster.log(id).is_empty() && stored(&cluster, id) >= 0);
        let Some(late) = late else { continue };
        cluster.cut(late);
        let other = 3 - first - late;
        safety.run_until(&mut cluster, 10_000, "the two settle", |c| {
            settled(c, &[first, other])
        });
        let mut committed = 0;
        for i in 0..20 {
            let entry = format!("kept {i:03}");
            committed = cluster.offer(entry.as_bytes()).expect("the leader appends");
            safety.run(&mut cluster, 1);
        }
        safety.run(&mut cluster, 1_000);
        assert!(cluster.commit_position(other) >= Some(committed), "{case}");

        // The first leader loses its log. The two with empty logs hear the third member
        // and store a term each.
        safety.wipe(&mut cluster, first);
        cluster.heal(late);
        let two = [first, late];
        safety.run_until(&mut cluster, 60_000, "each stores a term", |c| {
            two.iter().all(|&id| stored(c, id) >= 1)
        });
        cluster.cut(other);
        if two.iter().any(|&id| !cluster.log(id).is_empty()) {
            continue;
        }
        reached += 1;
        for id in two {
            safety.restart(&mut cluster, id);
            assert!(stored(&cluster, id) >= 1, "{case}: it kept its term");
        }
        nobody_is_elected(&mut cluster, &mut safety, two, &case);

        cluster.heal(other);
        safety.run_until(&mut cluster, 60_000, "the three settle", |c| {
            settled(c, &IDS)
        });
        for id in IDS {
            assert!(holds(&cluster.log(id), b"kept 000"), "{case}: member {id}");
            assert!(holds(&cluster.log(id), b"kept 019"), "{case}: member {id}");
        }
    }
    assert!(reached >= 4, "the scene was reached in {reached} seeds");
}

/// What the wait costs a new cluster (ADR 0229): its first leader stops before the other
/// two hold any of its log, and the two, which both voted for it, are started again. They
/// have a quorum and nothing was committed, and they wait for the first leader all the
/// same, since a lost log directory would leave them as they are. Under ADR 0174 they
/// elected between them. `cluster.voters_unheard` reads 1 on each. The first leader runs
/// again, and the three elect.
#[test]
fn a_new_clusters_two_voters_that_start_again_wait_for_the_first_leader() {
    for seed in 1..=8 {
        let case = format!("seed {seed}");
        let mut cluster = Cluster::with_election(&IDS, seed).expect("three members");
        let mut safety = Safety::new(&IDS);
        // No word of the leader's term reaches the others.
        for from in IDS {
            for to in IDS {
                if from != to {
                    cluster.hold_back_new_leadership_term(from, to);
                }
            }
        }
        safety.run_until(&mut cluster, 5_000, "a first leader", |c| {
            c.leader().is_some()
        });
        let first = cluster.leader().expect("a leader");
        let two: Vec<i32> = IDS.into_iter().filter(|&id| id != first).collect();
        let two = [two[0], two[1]];
        let term = stored(&cluster, first);
        safety.run_until(&mut cluster, 1_000, "both voted", |c| {
            two.iter().all(|&id| stored(c, id) >= term)
        });
        cluster.cut(first);
        for id in two {
            safety.restart(&mut cluster, id);
        }
        nobody_is_elected(&mut cluster, &mut safety, two, &case);
        for id in two {
            assert_eq!(
                cluster.election_state(id),
                Some(ElectionState::Canvass),
                "{case}: member {id}"
            );
        }

        cluster.heal(first);
        safety.run_until(&mut cluster, 70_000, "the three settle", |c| {
            settled(c, &IDS)
        });
    }
}
