//! A member whose last recordings of the log were deleted gives no vote until it has
//! caught up (`spec/cluster.md`, "A member's start"; ADR 0213; work item 853; CLAUDE.md,
//! invariant 1).
//!
//! Its record of terms is whole, so its log does not read as empty and ADR 0145's rule
//! for a lost log directory does not see it. What its start does see is a list that
//! names recordings the driver's catalog lacks.

mod elected_cluster;

use cavalry_raft::memory::Cluster;
use cavalry_raft::{ElectionState, Role};
use elected_cluster::{Safety, elected, holds, settled};

/// An entry every member holds.
const BY_ALL: &[u8] = b"committed by all three";

/// An entry the leader and the member whose recordings are deleted committed, while the
/// third was stopped.
const BY_TWO: &[u8] = b"committed by two";

/// The leader and one follower commit [`BY_TWO`] while the third member is stopped, in a
/// recording of its own when `a_second_recording`. Returns the leader, that follower,
/// the third, and where the entry begins.
fn committed_by_two(
    seed: u64,
    a_second_recording: bool,
    safety: &mut Safety,
) -> (Cluster, [i32; 3], i64) {
    let (mut cluster, leader) = elected(seed, safety);
    let [with, behind] = [(leader + 1) % 3, (leader + 2) % 3];
    let end = cluster.offer(BY_ALL).expect("the leader appends");
    safety.run_until(&mut cluster, 2_000, "all three commit", |cluster| {
        [leader, with, behind]
            .iter()
            .all(|&id| cluster.commit_position(id) >= Some(end))
    });
    cluster.halt(behind);
    if a_second_recording {
        cluster.end_recording(with);
    }
    let end_by_two = cluster.offer(BY_TWO).expect("the leader appends");
    safety.run_until(&mut cluster, 2_000, "two commit", |cluster| {
        [leader, with]
            .iter()
            .all(|&id| cluster.commit_position(id) >= Some(end_by_two))
    });
    assert!(!holds(&cluster.log(behind), BY_TWO));
    (cluster, [leader, with, behind], end)
}

/// The leader is lost, and the member whose recordings were deleted and the one that was
/// behind start: neither holds [`BY_TWO`], so nobody may lead. Then the leader is back,
/// the entry is there, the member catches up, and it votes again. With its only
/// recording deleted and with the last of two, and started once and twice, since the
/// first start writes the list anew and the second finds nothing missing.
#[test]
fn a_member_whose_last_recordings_were_deleted_elects_nobody_without_a_committed_entry() {
    for a_second_recording in [false, true] {
        for starts in [1, 2] {
            for seed in 1..=5 {
                let mut safety = Safety::new(&[0, 1, 2]);
                let (mut cluster, [leader, with, behind], end) =
                    committed_by_two(seed, a_second_recording, &mut safety);
                cluster.halt(leader);
                let from = if a_second_recording { end } else { 0 };
                safety.delete_recordings(&mut cluster, with, from);
                assert_eq!(cluster.append_position(with), Some(from));
                for _ in 1..starts {
                    safety.run(&mut cluster, 50);
                    safety.restart(&mut cluster, with);
                }
                cluster.resume(behind);
                for _ in 0..90_000 {
                    safety.run(&mut cluster, 1);
                    for id in [with, behind] {
                        assert_ne!(
                            cluster.role(id),
                            Some(Role::Leader),
                            "seed {seed}, {starts} starts, a second recording \
                             {a_second_recording}: member {id} leads without a committed \
                             entry"
                        );
                    }
                }
                for id in [with, behind] {
                    assert!(!holds(&cluster.log(id), BY_TWO), "member {id}");
                }
                let member = cluster.member(with).expect("a member");
                assert!(member.vote_floor() >= 0, "it withholds");

                cluster.resume(leader);
                safety.run_until(&mut cluster, 90_000, "all three follow", |cluster| {
                    settled(cluster, &[0, 1, 2])
                });
                let last = cluster.offer(b"after").expect("the leader appends");
                safety.run_until(&mut cluster, 20_000, "all three commit", |cluster| {
                    (0..3).all(|id| cluster.commit_position(id) >= Some(last))
                });
                for id in 0..3 {
                    assert!(holds(&cluster.log(id), BY_TWO), "member {id}");
                }
                safety.run_until(&mut cluster, 20_000, "it votes again", |cluster| {
                    cluster.member(with).expect("a member").vote_floor() == -1
                });
            }
        }
    }
}

/// A start that finds every recording its list names takes no floor: a member that was
/// stopped and started votes at once, and two of three elect.
#[test]
fn a_member_that_kept_its_recordings_votes_at_once() {
    for seed in 1..=5 {
        let mut safety = Safety::new(&[0, 1, 2]);
        let (mut cluster, [leader, with, behind], _) = committed_by_two(seed, true, &mut safety);
        cluster.halt(leader);
        safety.restart(&mut cluster, with);
        assert_eq!(cluster.member(with).expect("a member").vote_floor(), -1);
        cluster.resume(behind);
        safety.run_until(&mut cluster, 90_000, "the two elect", |cluster| {
            [with, behind]
                .iter()
                .all(|&id| cluster.election_state(id) == Some(ElectionState::Closed))
        });
        assert!(holds(&cluster.log(with), BY_TWO));
    }
}

/// Every member of a cluster of `voters` holds two recordings and both entries, and the
/// first `lost` of them have lost the last one when all start again. Steps until a
/// leader's election has closed, or for `limit_ms`, and returns the cluster and whether
/// one did.
///
/// With every voter's recording gone a committed entry is gone with them, so this steps
/// with no check of [`Safety`] once the members start again.
fn all_start_again(voters: i32, lost: i32, seed: u64, limit_ms: u64) -> (Cluster, bool) {
    let ids: Vec<i32> = (0..voters).collect();
    let mut safety = Safety::new(&ids);
    let mut cluster = Cluster::with_election(&ids, seed).expect("the members");
    safety.run_until(&mut cluster, 90_000, "a leader", |cluster| {
        ids.iter()
            .all(|&id| cluster.election_state(id) == Some(ElectionState::Closed))
    });
    let mut ends = [0; 2];
    for (end, entry) in ends.iter_mut().zip([BY_ALL, BY_TWO]) {
        *end = cluster.offer(entry).expect("the leader appends");
        safety.run_until(&mut cluster, 5_000, "all commit", |cluster| {
            ids.iter()
                .all(|&id| cluster.commit_position(id) >= Some(*end))
        });
        for &id in &ids {
            cluster.end_recording(id);
        }
    }
    for &id in &ids {
        if id < lost {
            cluster.delete_recordings_from(id, ends[0]);
        }
        cluster.restart(id);
        assert_eq!(
            cluster.append_position(id),
            Some(if id < lost { ends[0] } else { ends[1] })
        );
    }
    for _ in 0..limit_ms {
        cluster.step();
        if cluster
            .leader()
            .is_some_and(|id| cluster.election_state(id) == Some(ElectionState::Closed))
        {
            return (cluster, true);
        }
    }
    (cluster, false)
}

/// One voter that kept its log is enough: it is elected, by the votes of members that
/// withhold theirs from everybody else, and the others catch up with it and clear their
/// floors.
#[test]
fn the_one_voter_that_kept_its_log_leads_the_ones_that_lost_recordings() {
    for voters in [2, 3, 5] {
        for lost in 1..voters {
            for seed in 1..=5 {
                let (mut cluster, leads) = all_start_again(voters, lost, seed, 90_000);
                assert!(leads, "seed {seed}, {lost} of {voters}: nobody leads");
                let leader = cluster.leader().expect("a leader");
                assert!(leader >= lost, "member {leader} leads without its log");
                let caught_up = (0..90_000).any(|_| {
                    cluster.step();
                    (0..voters).all(|id| {
                        holds(&cluster.log(id), BY_TWO)
                            && cluster.member(id).expect("a member").vote_floor() == -1
                    })
                });
                assert!(
                    caught_up,
                    "seed {seed}, {lost} of {voters}: a floor is held"
                );
            }
        }
    }
}

/// With recordings gone from every voter nobody is elected: each withholds, and none can
/// say that the log it has left is all that was committed. An operator starts such a
/// cluster on new log directories (`docs/how-to/run-a-cluster.md`). A cluster of one
/// voter asks nobody, and leads with what is left.
#[test]
fn voters_that_all_lost_recordings_elect_nobody_and_an_only_voter_leads() {
    for seed in 1..=5 {
        for voters in [2, 3, 5] {
            let (cluster, leads) = all_start_again(voters, voters, seed, 120_000);
            assert!(!leads, "seed {seed}, {voters} voters: one leads");
            for id in 0..voters {
                assert_eq!(cluster.member(id).expect("a member").vote_floor(), 0);
            }
        }
        let (_, leads) = all_start_again(1, 1, seed, 10_000);
        assert!(leads, "seed {seed}: the only voter leads");
    }
}

/// An entry that a quorum of five committed in the second term.
const IN_THE_SECOND_TERM: &[u8] = b"committed in the second term";

/// Five voters. A member follows the second term without a vote in it, commits an entry
/// of it, and then loses its recordings from below that term's base, so that its record
/// loses the term too. The leader that the term deposed has not noticed yet, and is the
/// only one that answers the member when it starts. Behind that leader the member must
/// not clear its floor: with it and a voter that was away, the deposed leader's log would
/// be a quorum's, without the entry.
#[test]
fn a_member_that_lost_a_term_it_followed_clears_no_floor_behind_a_leader_that_term_deposed() {
    for seed in 1..=5 {
        let ids = [0, 1, 2, 3, 4];
        let mut safety = Safety::new(&ids);
        let mut cluster = Cluster::with_election(&ids, seed).expect("five members");
        safety.run_until(&mut cluster, 30_000, "the first election", |cluster| {
            settled(cluster, &ids)
        });
        let deposed = cluster.leader().expect("a leader");
        let first_term = cluster
            .member(deposed)
            .expect("a member")
            .leadership_term_id();
        let member = (deposed + 1) % 5;
        let others = [2, 3, 4].map(|next| (deposed + next) % 5);

        // Two entries, the member's in two recordings.
        let mut ends = [0; 2];
        for (end, entry) in ends.iter_mut().zip([BY_ALL, BY_TWO]) {
            *end = cluster.offer(entry).expect("the leader appends");
            safety.run_until(&mut cluster, 5_000, "all five commit", |cluster| {
                ids.iter()
                    .all(|&id| cluster.commit_position(id) >= Some(*end))
            });
            cluster.end_recording(member);
        }
        cluster.halt(member);

        // The others stop hearing the leader, which hears them until one stands.
        for other in others {
            cluster.cut_one_way(deposed, other);
        }
        safety.run_until(&mut cluster, 30_000, "one stands", |cluster| {
            others
                .iter()
                .any(|&id| cluster.election_state(id) == Some(ElectionState::Nominate))
        });
        for other in others {
            cluster.cut_between(deposed, other);
        }
        cluster.cut_between(deposed, member);
        safety.run_until(&mut cluster, 8_000, "one is elected", |cluster| {
            others
                .iter()
                .any(|&id| cluster.role(id) == Some(Role::Leader))
        });
        let next = others
            .into_iter()
            .find(|&id| cluster.role(id) == Some(Role::Leader))
            .expect("the next leader");
        let [with, away] = {
            let mut rest = others.into_iter().filter(|&id| id != next);
            [(); 2].map(|()| rest.next().expect("a follower"))
        };
        cluster.halt(away);
        let second_term = cluster.member(next).expect("a member").leadership_term_id();
        assert!(second_term > first_term);

        // The member follows the second term, in which it cast no vote.
        safety.restart(&mut cluster, member);
        safety.run_until(&mut cluster, 8_000, "three follow", |cluster| {
            [next, with, member].iter().all(|&id| {
                let it = cluster.member(id).expect("a member");
                it.election_state() == ElectionState::Closed && it.leader_member_id() == next
            })
        });
        let end = loop {
            if let Ok(end) = cluster.offer(IN_THE_SECOND_TERM) {
                break end;
            }
            safety.run(&mut cluster, 1);
        };
        assert!(holds(&cluster.log(next), IN_THE_SECOND_TERM));
        safety.run_until(&mut cluster, 2_000, "three commit", |cluster| {
            cluster.commit_position(next) >= Some(end)
        });

        let (_, candidate_term) = cluster.record_of_terms(member).expect("a member");
        assert!(
            candidate_term < second_term,
            "seed {seed}: the member voted in the second term, so this run shows nothing"
        );

        // Its recordings go from below the second term's base, and it meets the deposed
        // leader alone.
        safety.delete_recordings(&mut cluster, member, ends[0]);
        assert_eq!(cluster.append_position(member), Some(ends[0]));
        cluster.halt(next);
        cluster.halt(with);
        cluster.heal_between(deposed, member);
        assert_eq!(
            cluster.role(deposed),
            Some(Role::Leader),
            "seed {seed}: the deposed leader has noticed, so this run shows nothing"
        );
        safety.run(&mut cluster, 8_000);
        cluster.heal_between(deposed, away);
        cluster.resume(away);
        for _ in 0..90_000 {
            safety.run(&mut cluster, 1);
            assert!(
                cluster.member(member).expect("a member").vote_floor() >= 0,
                "seed {seed}: the member cleared its floor behind the deposed leader"
            );
        }

        // With a member that holds the entry back, all have it.
        for other in others {
            cluster.heal_between(deposed, other);
        }
        cluster.resume(next);
        cluster.resume(with);
        safety.run_until(&mut cluster, 120_000, "all five follow", |cluster| {
            settled(cluster, &ids)
                && ids
                    .iter()
                    .all(|&id| holds(&cluster.log(id), IN_THE_SECOND_TERM))
                && cluster.member(member).expect("a member").vote_floor() == -1
        });
    }
}

/// Three voters: one lost recordings and withholds, one holds the whole log, and the
/// leader's host is gone for good. The member that withholds votes only once every other
/// voter has reported, so nobody leads until the lost voter is started on a new log
/// directory. Then the one that holds the log leads, and the other two catch up
/// (`docs/how-to/run-a-cluster.md`).
#[test]
fn a_voter_started_on_a_new_log_directory_in_a_lost_hosts_place_ends_the_wait() {
    for seed in 1..=5 {
        let ids = [0, 1, 2];
        let mut safety = Safety::new(&ids);
        let (mut cluster, lost) = elected(seed, &mut safety);
        let [withholds, whole] = [(lost + 1) % 3, (lost + 2) % 3];
        let mut ends = [0; 2];
        for (end, entry) in ends.iter_mut().zip([BY_ALL, BY_TWO]) {
            *end = cluster.offer(entry).expect("the leader appends");
            safety.run_until(&mut cluster, 5_000, "all three commit", |cluster| {
                ids.iter()
                    .all(|&id| cluster.commit_position(id) >= Some(*end))
            });
            cluster.end_recording(withholds);
        }
        cluster.halt(lost);
        safety.delete_recordings(&mut cluster, withholds, ends[0]);
        safety.run(&mut cluster, 15_000);
        for _ in 0..60_000 {
            safety.run(&mut cluster, 1);
            for id in [withholds, whole] {
                assert_ne!(cluster.role(id), Some(Role::Leader), "seed {seed}");
            }
        }
        safety.wipe(&mut cluster, lost);
        safety.run_until(&mut cluster, 120_000, "all three catch up", |cluster| {
            settled(cluster, &ids)
                && ids.iter().all(|&id| {
                    holds(&cluster.log(id), BY_TWO)
                        && cluster.member(id).expect("a member").vote_floor() == -1
                })
        });
        assert_eq!(cluster.leader(), Some(whole), "seed {seed}");
    }
}

/// Three voters, and the leader's host is gone for good. The member that lost recordings
/// still has a longer log than the one that was behind, so it votes for nobody, and a lost
/// voter on a new log directory changes nothing. Once the member that withholds is started
/// on a new log directory too, the third leads and commits, without the entries that it
/// lacks: an operator gives those up (`docs/how-to/run-a-cluster.md`). So this steps with no
/// check of [`Safety`] from there.
#[test]
fn a_voter_shorter_than_the_one_that_withholds_leads_only_once_that_one_starts_anew() {
    for seed in 1..=5 {
        for both_anew in [false, true] {
            let ids = [0, 1, 2];
            let mut safety = Safety::new(&ids);
            let (mut cluster, [lost, withholds, behind], _) =
                committed_by_two(seed, true, &mut safety);
            cluster.end_recording(withholds);
            let kept = cluster.append_position(withholds).expect("a log");
            let end = cluster.offer(b"deleted later").expect("the leader appends");
            safety.run_until(&mut cluster, 2_000, "two commit", |cluster| {
                [lost, withholds]
                    .iter()
                    .all(|&id| cluster.commit_position(id) >= Some(end))
            });
            cluster.halt(lost);
            safety.delete_recordings(&mut cluster, withholds, kept);
            safety.restart(&mut cluster, behind);
            assert_eq!(cluster.append_position(withholds), Some(kept));
            assert!(cluster.append_position(behind) < Some(kept));
            safety.run(&mut cluster, 70_000);
            assert_eq!(cluster.leader(), None, "seed {seed}");
            cluster.wipe(lost);
            if both_anew {
                cluster.wipe(withholds);
            }
            let leads = (0..120_000).any(|_| {
                cluster.step();
                cluster.leader().is_some()
            });
            assert_eq!(leads, both_anew, "seed {seed}");
            if both_anew {
                assert_eq!(cluster.leader(), Some(behind), "seed {seed}");
                let caught_up = (0..90_000).any(|_| {
                    cluster.step();
                    settled(&cluster, &ids)
                        && ids
                            .iter()
                            .all(|&id| cluster.member(id).expect("a member").vote_floor() == -1)
                });
                assert!(caught_up, "seed {seed}: a floor is held");
                let after = cluster.offer(b"after").expect("the leader appends");
                let commits = (0..5_000).any(|_| {
                    cluster.step();
                    ids.iter()
                        .all(|&id| cluster.commit_position(id) >= Some(after))
                });
                assert!(commits, "seed {seed}: nothing is committed");
                for id in ids {
                    let log = cluster.log(id);
                    assert!(holds(&log, BY_ALL) && !holds(&log, BY_TWO));
                }
            }
        }
    }
}

/// Steps with no check until a member leads, for at most `limit_ms`.
fn leads_within(cluster: &mut Cluster, limit_ms: u64) -> Option<i32> {
    (0..limit_ms).find_map(|_| {
        cluster.step();
        cluster.leader()
    })
}

/// Offers one entry and steps until all three members have committed it.
fn all_commit_next(cluster: &mut Cluster, seed: u64) {
    let offered = (0..90_000).find_map(|_| {
        cluster.step();
        cluster.offer(b"next").ok()
    });
    let next = offered.expect("the leader appends");
    let committed = (0..90_000).any(|_| {
        cluster.step();
        (0..3).all(|id| cluster.commit_position(id) >= Some(next))
    });
    assert!(committed, "seed {seed}: all three commit what comes next");
}

/// Three voters, and nobody is lost for good. One is stopped, and its log directory is
/// not to be started again, as an operator does with one whose log was cut. One lost
/// recordings and withholds. The third is whole. The two that run elect nobody. With the
/// stopped one started on a new log directory the third leads. An entry that only the
/// kept directory still holds is given up with it, though two had committed it: that is
/// the price of the step (`docs/how-to/run-a-cluster.md`). All three commit what comes next.
/// The third is started again here, and so has been told no commit position. One that
/// runs on and was told more than it holds is in `commit_past_the_log.rs`.
#[test]
fn a_new_directory_in_a_stopped_voters_place_gives_up_what_only_the_old_one_holds() {
    for seed in 1..=10 {
        let ids = [0, 1, 2];
        let mut safety = Safety::new(&ids);
        let (mut cluster, [stopped, withholds, whole], end) =
            committed_by_two(seed, true, &mut safety);
        cluster.halt(stopped);
        cluster.delete_recordings_from(withholds, end);
        cluster.restart(withholds);
        // Started again, and not only resumed: what reached its host meanwhile is gone.
        cluster.restart(whole);
        assert_eq!(leads_within(&mut cluster, 300_000), None, "seed {seed}");
        assert!(holds(&cluster.log(stopped), BY_TWO), "seed {seed}");
        cluster.wipe(stopped);
        assert_eq!(
            leads_within(&mut cluster, 300_000),
            Some(whole),
            "seed {seed}"
        );
        assert!(holds(&cluster.log(whole), BY_ALL), "seed {seed}");
        assert!(!holds(&cluster.log(whole), BY_TWO), "seed {seed}");
        all_commit_next(&mut cluster, seed);
    }
}

/// Three voters, all started again. Two lost recordings and withhold, and each still has a
/// longer log than the third, which is whole and was behind. Nobody is elected, nor with
/// one of the two on a new log directory. With both on new ones the third leads, and all
/// catch up with it, without the entry that it lacks, and commit what comes next.
#[test]
fn the_whole_voter_leads_two_longer_ones_that_withhold_only_once_both_start_anew() {
    for seed in 1..=10 {
        for anew in 0..=2 {
            let ids = [0, 1, 2];
            let mut safety = Safety::new(&ids);
            let (mut cluster, [leader, with, whole], _) = committed_by_two(seed, true, &mut safety);
            let withhold = [leader, with];
            for id in withhold {
                cluster.end_recording(id);
            }
            let kept = cluster.append_position(with).expect("a log");
            let end = cluster.offer(b"deleted later").expect("the leader appends");
            safety.run_until(&mut cluster, 2_000, "two commit", |cluster| {
                withhold
                    .iter()
                    .all(|&id| cluster.commit_position(id) >= Some(end))
            });
            for id in withhold {
                cluster.delete_recordings_from(id, kept);
            }
            for id in ids {
                cluster.restart(id);
            }
            assert_eq!(leads_within(&mut cluster, 300_000), None, "seed {seed}");
            for id in withhold {
                assert_eq!(cluster.append_position(id), Some(kept), "seed {seed}");
                assert!(cluster.member(id).expect("a member").vote_floor() >= 0);
            }
            assert!(cluster.append_position(whole) < Some(kept), "seed {seed}");
            for &id in withhold.iter().take(anew) {
                cluster.wipe(id);
            }
            assert_eq!(
                leads_within(&mut cluster, 300_000),
                (anew == 2).then_some(whole),
                "seed {seed}, {anew} of two on new log directories"
            );
            if anew < 2 {
                continue;
            }
            let caught_up = (0..90_000).any(|_| {
                cluster.step();
                settled(&cluster, &ids)
                    && ids
                        .iter()
                        .all(|&id| cluster.member(id).expect("a member").vote_floor() == -1)
            });
            assert!(caught_up, "seed {seed}: a floor is held");
            for id in ids {
                let log = cluster.log(id);
                assert!(holds(&log, BY_ALL) && !holds(&log, BY_TWO), "member {id}");
            }
            all_commit_next(&mut cluster, seed);
        }
    }
}

/// A leader that is halted sends nothing, also to a follower that was halted before it
/// and runs again: an entry that this follower never received does not reach it.
#[test]
fn a_halted_leaders_log_reaches_no_member_that_runs_again() {
    for seed in 1..=5 {
        let mut safety = Safety::new(&[0, 1, 2]);
        let (mut cluster, [leader, with, behind], end) = committed_by_two(seed, true, &mut safety);
        cluster.halt(leader);
        cluster.halt(with);
        cluster.resume(behind);
        safety.run(&mut cluster, 5_000);
        assert_eq!(cluster.append_position(behind), Some(end), "seed {seed}");
        assert!(!holds(&cluster.log(behind), BY_TWO), "seed {seed}");
    }
}

/// A leader is halted while a follower waits for its log, the new term heard and the log
/// not joined yet. No image comes from a stopped host, so the follower does not get past
/// its wait behind this leader.
#[test]
fn no_image_of_a_halted_leaders_log_comes() {
    let mut waited = 0;
    for seed in 1..=10 {
        let mut cluster = Cluster::with_election(&[0, 1, 2], seed).expect("the members");
        let waits = |cluster: &Cluster| {
            (0..3).find(|&id| cluster.election_state(id) == Some(ElectionState::FollowerLogAwait))
        };
        for _ in 0..90_000 {
            if waits(&cluster).is_some() {
                break;
            }
            cluster.step();
        }
        let Some(follower) = waits(&cluster) else {
            continue;
        };
        let leader = (0..3)
            .find(|&id| cluster.role(id) == Some(Role::Leader))
            .expect("the follower waits for a leader's log");
        cluster.halt(leader);
        waited += 1;
        for _ in 0..5_000 {
            cluster.step();
            let state = cluster.election_state(follower);
            assert!(
                !matches!(
                    state,
                    Some(ElectionState::FollowerReady | ElectionState::Closed)
                ) || cluster
                    .member(follower)
                    .expect("a member")
                    .leader_member_id()
                    != leader,
                "seed {seed}: member {follower} is in {state:?} behind a halted leader"
            );
        }
    }
    assert!(waited > 0, "no follower was seen to wait");
}

/// An entry the leader and one follower committed last. The cut and the deletion take it
/// where the voter that is whole lacks it.
const LAST: &[u8] = b"committed last";

/// What each of three voters holds after one log was cut and the last recordings of
/// another were deleted. The cut one never has all it acknowledged, and does not know it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Left {
    /// The whole one holds every entry, and the two others less.
    WholeHasAll,
    /// The whole one was behind. [`BY_TWO`] is on the cut one alone.
    CutHasMore,
    /// The whole one was behind. [`BY_TWO`] is on the two others.
    BothHaveMore,
}

/// Three voters, `cut`, `withholds` and `whole`, all started again after a cut that the
/// first does not see ([`Cluster::truncate_log_unseen`]) and a deletion that the second
/// does. None has run yet. What was committed can be gone with both, so nothing here runs
/// under the check of [`Safety`].
fn one_cut_one_withholds(left: Left, seed: u64) -> (Cluster, [i32; 3]) {
    let mut safety = Safety::new(&[0, 1, 2]);
    let (mut cluster, [leader, with, behind], end) = committed_by_two(seed, true, &mut safety);
    cluster.end_recording(with);
    let by_two = cluster.append_position(leader).expect("a log");
    let last = cluster.offer(LAST).expect("the leader appends");
    safety.run_until(&mut cluster, 2_000, "two commit", |cluster| {
        [leader, with]
            .iter()
            .all(|&id| cluster.commit_position(id) >= Some(last))
    });
    let (cut, whole) = match left {
        Left::WholeHasAll => (behind, leader),
        Left::CutHasMore | Left::BothHaveMore => (leader, behind),
    };
    let (cut_to, delete_from) = match left {
        Left::WholeHasAll => (end - 1, end),
        Left::CutHasMore => (by_two, end),
        Left::BothHaveMore => (by_two, by_two),
    };
    for id in 0..3 {
        cluster.halt(id);
    }
    cluster.truncate_log_unseen(cut, cut_to);
    cluster.delete_recordings_from(with, delete_from);
    for id in 0..3 {
        cluster.restart(id);
    }
    assert!(cluster.append_position(cut) <= Some(cut_to), "it is cut");
    (cluster, [cut, with, whole])
}

/// The member of `ids` that leads, its election closed.
fn leads_closed(cluster: &Cluster, ids: &[i32]) -> Option<i32> {
    ids.iter().copied().find(|&id| {
        cluster.role(id) == Some(Role::Leader)
            && cluster.election_state(id) == Some(ElectionState::Closed)
    })
}

/// Three voters run: one whose log was cut and that does not know it, one that withholds
/// its vote, and one that is whole. The first and the last are a quorum and both vote, so
/// they elect at once, the one with the longer log of the two. So the steps for a cluster
/// without a leader are not for this state (`docs/how-to/run-a-cluster.md`). An entry that
/// one of these two still held is on all three then.
#[test]
fn a_cut_voter_and_a_whole_one_elect_beside_one_that_withholds() {
    for left in [Left::WholeHasAll, Left::CutHasMore, Left::BothHaveMore] {
        for seed in 1..=20 {
            let (mut cluster, [cut, with, whole]) = one_cut_one_withholds(left, seed);
            let leader = leads_within(&mut cluster, 1_000);
            let longer = if left == Left::WholeHasAll {
                whole
            } else {
                cut
            };
            assert_eq!(leader, Some(longer), "{left:?}, seed {seed}");
            all_commit_next(&mut cluster, seed);
            for id in [cut, with, whole] {
                let log = cluster.log(id);
                assert!(
                    holds(&log, BY_ALL) && holds(&log, BY_TWO),
                    "{left:?}, seed {seed}: member {id}"
                );
                assert_eq!(holds(&log, LAST), left == Left::WholeHasAll);
            }
        }
    }
}

/// The same three, and the cut one ran for a moment, or not at all, and was then stopped
/// for good: it can have reported its cut end, voted, and led. Where the two others elect
/// nobody in five minutes, the page's steps follow in their order: the cut one starts on a
/// new log directory, and after five more minutes without a leader the one that withholds
/// does too. The one that is whole leads then. Every entry that it held is on all three in
/// the end, and they commit what comes next. What it lacked is given up, as the page says,
/// and that is all that is: [`BY_TWO`], where only the kept directories still hold it.
#[test]
fn the_steps_after_a_cut_one_was_stopped_give_up_only_what_the_whole_one_lacks() {
    for left in [Left::WholeHasAll, Left::CutHasMore, Left::BothHaveMore] {
        // Runs without a leader, those that needed the second step, and those that gave
        // an entry up.
        let (mut without, mut second, mut gave_up) = (0, 0, 0);
        for ran in [0, 100, 400] {
            for seed in 1..=4 {
                let name = format!("{left:?}, ran {ran} ms, seed {seed}");
                let (mut cluster, [cut, with, whole]) = one_cut_one_withholds(left, seed);
                cluster.run_ms(ran);
                cluster.halt(cut);
                let elected = (0..300_000).any(|_| {
                    cluster.step();
                    leads_closed(&cluster, &[with, whole]).is_some()
                });
                let held = cluster.log(whole);
                assert!(holds(&held, BY_ALL), "{name}");
                if !elected {
                    without += 1;
                    cluster.wipe(cut);
                    if leads_within(&mut cluster, 300_000).is_none() {
                        second += 1;
                        cluster.wipe(with);
                        assert!(leads_within(&mut cluster, 300_000).is_some(), "{name}");
                    }
                    assert_eq!(cluster.leader(), Some(whole), "{name}");
                    gave_up += i32::from(!holds(&held, BY_TWO));
                    all_commit_next(&mut cluster, seed);
                    for id in [cut, with, whole] {
                        let log = cluster.log(id);
                        for entry in [BY_ALL, BY_TWO, LAST] {
                            assert_eq!(holds(&log, entry), holds(&held, entry), "{name}: {id}");
                        }
                    }
                }
            }
        }
        println!(
            "{left:?}: {without} of 12 without a leader, {second} took the second step, {gave_up} gave up an entry"
        );
        assert!(without > 0, "{left:?}: the state is made");
        assert_eq!(second > 0, left == Left::BothHaveMore, "{left:?}");
        assert_eq!(gave_up > 0, left != Left::WholeHasAll, "{left:?}");
    }
}

/// Five voters. An entry is on the leader, on one whose log is then cut, and on one more:
/// a quorum, and no more than that. The cut one stays stopped, with its directory kept. The
/// four others hold every committed entry between them, so the one they elect has them all.
/// Then the cut one is started on a new log directory, catches up, and all five commit what
/// comes next. That is the one step that the page has for five voters
/// (`docs/how-to/run-a-cluster.md`). Every check of [`Safety`] runs to the end.
#[test]
fn four_of_five_go_on_without_the_cut_one_and_it_comes_back_on_a_new_directory() {
    for seed in 1..=4 {
        for the_cut_one_led in [false, true] {
            let ids = [0, 1, 2, 3, 4];
            let mut safety = Safety::new(&ids);
            let mut cluster = Cluster::with_election(&ids, seed).expect("the members");
            safety.run_until(&mut cluster, 90_000, "a leader", |cluster| {
                settled(cluster, &ids)
            });
            let leader = cluster.leader().expect("a leader");
            let end = cluster.offer(BY_ALL).expect("the leader appends");
            safety.run_until(&mut cluster, 5_000, "all commit", |cluster| {
                ids.iter()
                    .all(|&id| cluster.commit_position(id) >= Some(end))
            });
            let other = |n: i32| (leader + n) % 5;
            for behind in [other(3), other(4)] {
                cluster.halt(behind);
            }
            let last = cluster.offer(BY_TWO).expect("the leader appends");
            safety.run_until(&mut cluster, 5_000, "three commit", |cluster| {
                [leader, other(1), other(2)]
                    .iter()
                    .all(|&id| cluster.commit_position(id) >= Some(last))
            });
            let cut = if the_cut_one_led { leader } else { other(1) };
            cluster.halt(cut);
            safety.truncate_log_unseen(&mut cluster, cut, end);
            let four: Vec<i32> = ids.iter().copied().filter(|&id| id != cut).collect();
            for &id in &four {
                safety.restart(&mut cluster, id);
            }
            safety.run_until(&mut cluster, 300_000, "the four elect", |cluster| {
                settled(cluster, &four)
            });
            safety.wipe(&mut cluster, cut);
            safety.run_until(&mut cluster, 90_000, "it has caught up", |cluster| {
                settled(cluster, &ids) && cluster.member(cut).expect("a member").vote_floor() == -1
            });
            let next = cluster.offer(b"next").expect("the leader appends");
            safety.run_until(&mut cluster, 20_000, "all five commit", |cluster| {
                ids.iter()
                    .all(|&id| cluster.commit_position(id) >= Some(next))
            });
            for id in ids {
                let log = cluster.log(id);
                assert!(
                    holds(&log, BY_ALL) && holds(&log, BY_TWO),
                    "seed {seed}: member {id}"
                );
            }
        }
    }
}

/// One cut that its member does not see is enough. The leader and a follower committed an
/// entry, the follower's log is cut before it, and the leader is stopped. The two others
/// elect without the entry, and nothing that they count says so: what the page calls the
/// known limit (`docs/how-to/run-a-cluster.md`; work item 856). The stopped leader's log is
/// the only copy, and its start cuts the entry from it. So the page has it copied first.
/// Work item 856 turns this test around.
#[test]
fn one_unseen_cut_loses_an_entry_that_the_stopped_leaders_log_keeps_until_its_start() {
    for seed in 1..=20 {
        let mut safety = Safety::new(&[0, 1, 2]);
        let (mut cluster, [leader, cut, behind], end) = committed_by_two(seed, true, &mut safety);
        cluster.halt(leader);
        cluster.halt(cut);
        cluster.truncate_log_unseen(cut, end);
        cluster.restart(cut);
        cluster.resume(behind);
        assert!(leads_within(&mut cluster, 30_000).is_some(), "seed {seed}");
        for id in [cut, behind] {
            assert!(!holds(&cluster.log(id), BY_TWO), "seed {seed}: {id}");
            let counts = cluster.counts(id).expect("its counts");
            assert_eq!(
                [
                    counts.votes_withheld,
                    counts.log_truncations,
                    counts.truncations_refused,
                    counts.committed_bytes_given_up,
                ],
                [0; 4],
                "seed {seed}: {id}"
            );
        }
        assert!(holds(&cluster.log(leader), BY_TWO), "seed {seed}");
        cluster.restart(leader);
        all_commit_next(&mut cluster, seed);
        for id in [leader, cut, behind] {
            assert!(!holds(&cluster.log(id), BY_TWO), "seed {seed}: {id}");
        }
    }
}
