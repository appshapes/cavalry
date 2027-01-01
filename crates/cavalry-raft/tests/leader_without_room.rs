//! A leader whose log directory has no room, in memory (`spec/cluster.md`, "The commit
//! position"; ADR 0201; CLAUDE.md, invariants 1 and 3): it gives up leadership in the
//! cycle that finds its recording stopped, another member leads, and the cluster
//! commits again with nobody's help, also when the log of the member with no room is
//! the longest among those that run, which nobody else can lead past.

mod elected_cluster;

use cavalry_proto::cluster::MAX_MEMBERS;
use cavalry_raft::memory::Cluster;
use cavalry_raft::{ElectionState, Refused, Role};
use elected_cluster::{Safety, elected};

/// How long the cluster may take to commit again after its leader's recording stopped,
/// in the ordinary case, where the others hold as much of the log as the leader: the
/// others elect as soon as they have heard each other. The bound is the leader
/// heartbeat timeout and an election, which is also what a leader that dies costs.
const ORDINARY_MS: u64 = 12_000;

fn others(leader: i32) -> [i32; 2] {
    [(leader + 1) % 3, (leader + 2) % 3]
}

/// Offers entries until one of them is committed by a leader that is not `member`.
fn commits_without(
    safety: &mut Safety,
    cluster: &mut Cluster,
    member: i32,
    limit_ms: u64,
) -> Option<u64> {
    let mut offered = None;
    for ms in 0..limit_ms {
        if let Some(leader) = cluster.leader()
            && leader != member
        {
            match offered {
                None => offered = cluster.offer(b"after").ok(),
                Some(end) if cluster.commit_position(leader) >= Some(end) => return Some(ms),
                Some(_) => {}
            }
        }
        safety.run(cluster, 1);
    }
    None
}

#[test]
fn the_cluster_commits_again_when_its_leaders_disk_is_full() {
    for seed in 1..=20 {
        let mut safety = Safety::new(&[0, 1, 2]);
        let (mut cluster, leader) = elected(seed, &mut safety);
        cluster.offer(b"before").expect("the leader appends");
        safety.run(&mut cluster, 500);
        let term = cluster
            .member(leader)
            .expect("a member")
            .leadership_term_id();

        cluster.fill(leader);
        cluster.offer(b"no room").expect("the publication takes it");
        let took = commits_without(&mut safety, &mut cluster, leader, ORDINARY_MS)
            .unwrap_or_else(|| panic!("seed {seed}: no commit within {ORDINARY_MS} ms"));
        println!("seed {seed}: committed again after {took} ms");
        let member = cluster.member(leader).expect("a member");
        assert_eq!(member.leader_recordings_stopped(), 1);
        assert_eq!(member.role(), Role::Follower);
        assert!(
            member.leadership_term_id() > term,
            "it follows the next term"
        );
    }
}

/// A leader stalled while its driver runs: its recording stops, the followers record
/// and report entries that it does not hold, and the reports wait for it. When it runs
/// again it reads them and then its own stop, in one cycle, and commits none of it: its
/// commit position is what it was, at or below what its own recording synced. It waits
/// for no voter: its followers cleared their vote floors long before.
#[test]
fn a_stalled_leader_that_finds_its_recording_stopped_commits_nothing_more() {
    let mut safety = Safety::new(&[0, 1, 2]);
    let (mut cluster, leader) = elected(3, &mut safety);
    cluster.offer(b"before").expect("the leader appends");
    safety.run(&mut cluster, 500);
    let commit = cluster.commit_position(leader).expect("a member");
    assert_eq!(cluster.append_position(leader), Some(commit));

    cluster.fill(leader);
    let end = cluster.offer(b"no room").expect("the publication takes it");
    cluster.stall(leader);
    safety.run(&mut cluster, 1_000);
    for follower in others(leader) {
        assert_eq!(cluster.append_position(follower), Some(end));
    }
    cluster.unstall(leader);
    safety.run(&mut cluster, 1);
    let member = cluster.member(leader).expect("a member");
    assert_eq!(member.role(), Role::Follower);
    assert_eq!(member.election_state(), ElectionState::Init);
    assert_eq!(member.leader_recordings_stopped(), 1);
    assert!(!member.leader_waits_for_voters());
    assert_eq!(member.commit_position(), commit);
    assert_eq!(cluster.append_position(leader), Some(commit));
}

/// The member with no room holds the longest log: what it recorded last reached no
/// other member. No other member can lead, since it votes against each candidate whose
/// log is behind its own and a ballot with a vote against makes no leader. It stands
/// aside for 20 s, and then leads once more, with its disk still full: a quorum takes
/// its log up to its end before it appends the entry that stops its new recording. The
/// others are then no longer behind, and one of them leads.
#[test]
fn a_member_without_room_whose_log_is_longest_leads_once_to_pass_its_log_on() {
    for seed in 1..=10 {
        let mut safety = Safety::new(&[0, 1, 2]);
        let (mut cluster, leader) = elected(seed, &mut safety);
        cluster.offer(b"before").expect("the leader appends");
        safety.run(&mut cluster, 500);
        // Its sender stands still, so that these entries are in its own log alone.
        let sent = cluster.append_position(leader);
        cluster.hold_sender(leader, sent);
        for _ in 0..5 {
            cluster.offer(b"its own").expect("the leader appends");
        }
        safety.run(&mut cluster, 5);
        let tail = cluster.append_position(leader);
        assert!(tail > sent);
        cluster.fill(leader);
        cluster.offer(b"no room").expect("the publication takes it");

        let took = commits_without(&mut safety, &mut cluster, leader, 45_000)
            .unwrap_or_else(|| panic!("seed {seed}: the cluster is stuck"));
        println!("seed {seed}: committed again after {took} ms");
        assert!(took > 20_000, "it stood aside first");
        let member = cluster.member(leader).expect("a member");
        assert_eq!(member.leader_recordings_stopped(), 2, "it led once more");
        for other in others(leader) {
            assert!(
                cluster.append_position(other) >= tail,
                "the tail was passed on"
            );
        }
    }
}

/// The wait runs on when the directory has room again, and starting the member again
/// ends it: what `cluster-recording-stopped` tells an operator. Held with a cluster's
/// only voter, which nobody else can lead for, after the second time it gave up, when
/// the wait is 40 s.
#[test]
fn starting_a_member_again_ends_its_wait() {
    for starts_again in [false, true] {
        let mut safety = Safety::new(&[0]);
        let mut cluster = Cluster::with_election(&[0], 1).expect("one member");
        safety.run(&mut cluster, 20);
        let before = cluster.offer(b"before").expect("the leader appends");
        safety.run(&mut cluster, 20);
        assert_eq!(cluster.commit_position(0), Some(before));
        cluster.fill(0);
        cluster.offer(b"no room").expect("the publication takes it");
        let gave_up = |cluster: &Cluster| {
            let member = cluster.member(0).expect("a member");
            member.leader_recordings_stopped()
        };
        let mut ms = 0;
        while gave_up(&cluster) < 2 {
            safety.run(&mut cluster, 1);
            ms += 1;
            assert!(ms < 25_000, "it did not try again");
        }
        assert!(ms > 20_000, "it stood aside for 20 s first");

        cluster.free(0);
        if starts_again {
            safety.restart(&mut cluster, 0);
        }
        let mut waited = 0;
        while cluster.role(0) != Some(Role::Leader) {
            safety.run(&mut cluster, 1);
            waited += 1;
            assert!(waited < 45_000, "it did not lead again");
        }
        println!("started again: {starts_again}; it led after {waited} ms");
        safety.run(&mut cluster, 20);
        assert!(
            cluster.commit_position(0) > Some(before),
            "it commits again"
        );
        if starts_again {
            assert!(waited < 1_000, "the start did not end the wait");
        } else {
            assert!(waited > 39_000, "it did not wait 40 s");
        }
    }
}

/// The same with one of the others stopped and the one that runs behind both: it lacks
/// entries that are committed, so the member with no room votes against it. That
/// member leads once more and passes them on, and the other then leads with its vote.
/// No quorum can write until the stopped member comes back, and the cluster commits
/// again as soon as it does.
#[test]
fn a_member_without_room_passes_committed_entries_on_to_the_only_other_that_runs() {
    let mut safety = Safety::new(&[0, 1, 2]);
    let (mut cluster, leader) = elected(5, &mut safety);
    let [stopped, behind] = others(leader);
    // Long enough for each follower to clear the vote floor of its first join: one that
    // holds it votes for nobody (ADR 0161).
    cluster.offer(b"before").expect("the leader appends");
    safety.run(&mut cluster, 1_000);
    cluster.halt(behind);
    for _ in 0..5 {
        cluster
            .offer(b"committed by two")
            .expect("the leader appends");
    }
    safety.run(&mut cluster, 500);
    let committed = cluster.commit_position(leader).expect("a member");
    assert_eq!(cluster.append_position(stopped), Some(committed));
    assert!(cluster.append_position(behind) < Some(committed));
    cluster.halt(stopped);
    cluster.cut(behind);
    cluster.resume(behind);
    cluster.fill(leader);
    cluster.offer(b"no room").expect("the publication takes it");
    safety.run(&mut cluster, 5);
    cluster.heal(behind);

    safety.run_until(&mut cluster, 1_000, "the leader gives up", |cluster| {
        cluster.role(leader) != Some(Role::Leader)
    });
    let waited = safety.run_until(&mut cluster, 60_000, "it leads once more", |cluster| {
        cluster.leader() == Some(leader)
    });
    // That term passes the log on. An offer is refused until its election closes, which
    // it does when the new recording has started and stops only at the term's first
    // entry. Nothing above the log passed on is committed in it.
    let passed_on = cluster.append_position(leader);
    let (mut led, mut closed) = (0, 0);
    while cluster.role(leader) == Some(Role::Leader) {
        if cluster.election_state(leader) == Some(ElectionState::Closed) {
            closed += 1;
        } else {
            assert_eq!(cluster.offer(b"not taken"), Err(Refused::Election));
        }
        assert!(cluster.commit_position(leader) <= passed_on);
        safety.run(&mut cluster, 1);
        led += 1;
        assert!(led < 15_000, "it never gave its second term up");
    }
    let next = safety.run_until(&mut cluster, 60_000, "the other leads", |cluster| {
        cluster.leader() == Some(behind)
    });
    println!(
        "it led again after {waited} ms, for {led} ms, {closed} of them with its election \
         closed, and the other led {next} ms later"
    );
    assert!(cluster.append_position(behind) >= Some(committed));
    cluster.resume(stopped);
    let took = commits_without(&mut safety, &mut cluster, leader, 30_000)
        .expect("two members that can write commit");
    println!("committed again {took} ms after the stopped member came back");
}

/// The other case of a committed entry that only two hold: the leader without room and a
/// voter that runs, while the third runs and lacks it. The third canvasses with them and
/// cannot lead, since each of the two votes against a log behind its own. The voter that
/// holds the entry leads next, and the entry is the same on all three afterwards
/// (invariant 1). In the test above the voter that holds it is stopped.
#[test]
fn a_committed_entry_that_one_other_voter_holds_survives_the_give_up() {
    for seed in 1..=10 {
        let mut safety = Safety::new(&[0, 1, 2]);
        let (mut cluster, leader) = elected(seed, &mut safety);
        let [holds, lacks] = others(leader);
        cluster.offer(b"before").expect("the leader appends");
        safety.run(&mut cluster, 1_000);
        cluster.cut(lacks);
        let committed = cluster
            .offer(b"committed by two")
            .expect("the leader appends");
        // The third has left the leader's log by then, and canvasses.
        safety.run(&mut cluster, 12_000);
        assert!(cluster.commit_position(leader) >= Some(committed));
        assert!(cluster.append_position(holds) >= Some(committed));
        assert!(cluster.append_position(lacks) < Some(committed));
        let entry = cluster.log_to(leader, committed);
        cluster.fill(leader);
        cluster.offer(b"no room").expect("the publication takes it");
        safety.run_until(&mut cluster, 1_000, "the leader gives up", |cluster| {
            cluster.role(leader) != Some(Role::Leader)
        });
        assert!(cluster.append_position(lacks) < Some(committed));
        cluster.heal(lacks);

        safety.run_until(&mut cluster, 15_000, "one of them leads", |cluster| {
            cluster.leader().is_some()
        });
        assert_eq!(cluster.leader(), Some(holds), "seed {seed}");
        let took = safety.run_until(&mut cluster, 15_000, "all three hold it", |cluster| {
            [leader, holds, lacks]
                .iter()
                .all(|&id| cluster.append_position(id) >= Some(committed))
        });
        for id in [leader, holds, lacks] {
            assert_eq!(
                cluster.log_to(id, committed),
                entry,
                "seed {seed}, member {id}"
            );
        }
        let commits = commits_without(&mut safety, &mut cluster, leader, 15_000)
            .unwrap_or_else(|| panic!("seed {seed}: the cluster is stuck"));
        let led = cluster.counts(lacks).expect("a member").terms_led;
        assert_eq!(led, 0, "seed {seed}: the voter that lacked it led a term");
        println!(
            "seed {seed}: member {holds} leads, all three hold the entry {took} ms after, and \
             the cluster commits {commits} ms after that"
        );
    }
}

/// A new cluster's leader that runs out of room at its first entry, before its followers
/// have cleared their vote floors, on paths that lose its floor answers: it leads on and
/// commits nothing, because nobody could be elected without it, also after it stood
/// still for a time. Once the answers arrive it gives up, and the cluster commits.
#[test]
fn a_new_clusters_leader_without_room_waits_until_a_quorum_can_vote() {
    let ids = [0, 1, 2];
    let mut longest = 0;
    for seed in 1..=20 {
        let mut safety = Safety::new(&ids);
        let mut cluster = Cluster::with_election(&ids, seed).expect("three members");
        safety.run_until(&mut cluster, 5_000, "a leader", |cluster| {
            cluster.leader().is_some()
        });
        let leader = cluster.leader().expect("a leader");
        cluster.fill(leader);
        let followers = ids.into_iter().filter(|&id| id != leader);
        for follower in followers.clone() {
            cluster.lose_floor_answers_to(follower, true);
        }
        safety.run(&mut cluster, 500);
        cluster.stall(leader);
        safety.run(&mut cluster, 500);
        cluster.unstall(leader);
        safety.run(&mut cluster, 1);
        let member = cluster.member(leader).expect("a member");
        assert_eq!(member.role(), Role::Leader, "seed {seed}");
        assert!(member.leader_waits_for_voters(), "seed {seed}");
        assert_eq!(member.leader_recordings_stopped(), 0, "seed {seed}");
        assert_eq!(cluster.commit_position(leader), Some(0), "seed {seed}");

        for follower in followers {
            cluster.lose_floor_answers_to(follower, false);
        }
        let mut waited = 0;
        while cluster.member(leader).expect("a member").role() == Role::Leader {
            safety.run(&mut cluster, 1);
            assert_eq!(cluster.commit_position(leader), Some(0), "seed {seed}");
            waited += 1;
            assert!(waited < 1_000, "seed {seed}: it waited {waited} ms");
        }
        longest = longest.max(waited);
        let member = cluster.member(leader).expect("a member");
        assert_eq!(member.leader_recordings_stopped(), 1, "seed {seed}");
        assert!(!member.leader_waits_for_voters(), "seed {seed}");
        commits_without(&mut safety, &mut cluster, leader, 45_000)
            .unwrap_or_else(|| panic!("seed {seed}: the cluster is stuck"));
    }
    println!("it gave up at most {longest} ms after its answers arrived");
}

/// The leader has no room even for the files a recording begins with, and its log is the
/// longest. The term it leads next has no recording at all: it passes its log on all
/// the same, before it gives that term up, appends nothing in it, and the others then
/// elect one of themselves. A leader that gave up at once would win every election and
/// lead no term, and the cluster would never commit again.
#[test]
fn a_member_whose_recording_is_refused_passes_its_log_on_before_it_gives_up() {
    for seed in 1..=10 {
        let mut safety = Safety::new(&[0, 1, 2]);
        let (mut cluster, leader) = elected(seed, &mut safety);
        cluster.offer(b"before").expect("the leader appends");
        safety.run(&mut cluster, 500);
        let sent = cluster.append_position(leader);
        cluster.hold_sender(leader, sent);
        for _ in 0..5 {
            cluster.offer(b"its own").expect("the leader appends");
        }
        safety.run(&mut cluster, 5);
        let tail = cluster.append_position(leader);
        assert!(tail > sent);
        cluster.fill(leader);
        cluster.refuse_recordings(leader, true);
        cluster.offer(b"no room").expect("the publication takes it");

        let took = commits_without(&mut safety, &mut cluster, leader, 60_000)
            .unwrap_or_else(|| panic!("seed {seed}: the cluster is stuck"));
        println!("seed {seed}: committed again after {took} ms");
        let member = cluster.member(leader).expect("a member");
        assert_eq!(member.leader_recordings_stopped(), 2, "it led once more");
        assert_eq!(cluster.append_position(leader), tail, "with no recording");
        for other in others(leader) {
            assert!(
                cluster.append_position(other) >= tail,
                "the tail was passed on"
            );
        }
    }
}

/// Five voters. Three of them hold a vote floor and are still on their way to the live
/// log when the leader's recording stops: two that started late, and one whose log
/// directory was replaced. The live log goes on past where the recording ends, since
/// the fifth follows it, so no replay can bring the three to it: they never clear their
/// floors behind this leader. It sees that an election in which every voter reports
/// could make a leader, gives up once that has held for the leader heartbeat timeout,
/// and the fifth, whose log is the longest, leads.
#[test]
fn voters_that_can_no_longer_join_do_not_hold_a_leader_without_room() {
    let ids = [0, 1, 2, 3, 4];
    for seed in 1..=3 {
        let mut safety = Safety::new(&ids);
        let mut cluster = Cluster::with_election(&ids, seed).expect("five members");
        // Every voter reports before the first leader, and then two are held.
        safety.run_until(&mut cluster, 10_000, "a leader", |cluster| {
            cluster.leader().is_some()
        });
        let leader = cluster.leader().expect("a leader");
        let mut rest = ids.into_iter().filter(|&id| id != leader);
        let [follows, replaced, late, later] = [(); 4].map(|()| rest.next().expect("five"));
        safety.run(&mut cluster, 3_000);
        cluster.set_replay_rate(1);
        for _ in 0..400 {
            let _ = cluster.offer(b"before");
            safety.run(&mut cluster, 1);
        }
        safety.run(&mut cluster, 500);
        for member in [late, later, replaced] {
            safety.wipe(&mut cluster, member);
        }
        safety.run_until(&mut cluster, 5_000, "three catch up", |cluster| {
            [replaced, late, later]
                .iter()
                .all(|&id| cluster.election_state(id) == Some(ElectionState::FollowerCatchup))
        });
        cluster.fill(leader);
        for _ in 0..5 {
            cluster.offer(b"no room").expect("the publication takes it");
        }
        safety.run(&mut cluster, 5);
        assert!(cluster.append_position(follows) > cluster.append_position(leader));
        let member = cluster.member(leader).expect("a member");
        assert!(member.leader_waits_for_voters(), "seed {seed}");

        let took = commits_without(&mut safety, &mut cluster, leader, 120_000)
            .unwrap_or_else(|| panic!("seed {seed}: the cluster is stuck"));
        println!("seed {seed}: committed again after {took} ms");
        let member = cluster.member(leader).expect("a member");
        assert_eq!(member.leader_recordings_stopped(), 1, "seed {seed}");
    }
}

/// Both followers of a new leader hold a vote floor and have recorded entries that the
/// leader could not, and then both lose its log's image, and the log goes on. Neither can
/// join it again at the end it has, neither stands, and each votes against a log behind its own: no
/// election makes a leader. The leader names the one with the lower id, and the other
/// once that one's log directory is replaced; then the cluster elects by itself. This
/// is what `cavalry doctor` and `docs/how-to/run-a-cluster.md` tell an operator to do.
#[test]
fn a_leader_without_room_names_each_member_whose_log_directory_is_to_be_replaced() {
    for seed in 1..=3 {
        let ids = [0, 1, 2];
        let mut safety = Safety::new(&ids);
        let mut cluster = Cluster::with_election(&ids, seed).expect("three members");
        safety.run_until(&mut cluster, 5_000, "a leader", |cluster| {
            cluster.leader().is_some()
        });
        let leader = cluster.leader().expect("a leader");
        let mut followers = others(leader);
        followers.sort_unstable();
        for follower in followers {
            cluster.lose_floor_answers_to(follower, true);
        }
        safety.run_until(&mut cluster, 10_000, "both follow", |cluster| {
            followers
                .iter()
                .all(|&id| cluster.election_state(id) == Some(ElectionState::Closed))
        });
        safety.run(&mut cluster, 100);
        cluster.fill(leader);
        for _ in 0..3 {
            cluster.offer(b"no room").expect("the publication takes it");
        }
        safety.run(&mut cluster, 50);
        for follower in followers {
            assert!(cluster.append_position(follower) > cluster.append_position(leader));
            // The log goes on before it can join again at the end it has.
            cluster.lose_image(follower);
            cluster.offer(b"past it").expect("the publication takes it");
            safety.run(&mut cluster, 5);
            cluster.lose_floor_answers_to(follower, false);
        }
        let waits_on = |cluster: &Cluster| {
            cluster
                .member(leader)
                .expect("a member")
                .leader_waits_on_member()
        };
        for follower in followers {
            safety.run(&mut cluster, 30_000);
            assert_eq!(cluster.role(leader), Some(Role::Leader), "seed {seed}");
            assert_eq!(waits_on(&cluster), Some(follower), "seed {seed}");
            safety.wipe(&mut cluster, follower);
        }
        let took = commits_without(&mut safety, &mut cluster, leader, 120_000)
            .unwrap_or_else(|| panic!("seed {seed}: the cluster is stuck"));
        println!("seed {seed}: committed again {took} ms after the second");
        assert_eq!(waits_on(&cluster), None, "seed {seed}");
    }
}

/// The same state with the other voter stopped and behind: the leader names nobody. The
/// log that the member ahead holds is the only other copy of what the two committed, and
/// were it replaced and the leader's disk lost then, the voter that was stopped could be
/// elected without those entries. Starting that voter ends the wait, with no log
/// directory replaced (ADR 0201).
#[test]
fn a_leader_without_room_names_no_member_while_a_voter_is_stopped_and_behind() {
    for seed in 1..=3 {
        let ids = [0, 1, 2];
        let mut safety = Safety::new(&ids);
        let mut cluster = Cluster::with_election(&ids, seed).expect("three members");
        safety.run_until(&mut cluster, 5_000, "a leader", |cluster| {
            cluster.leader().is_some()
        });
        let leader = cluster.leader().expect("a leader");
        let [ahead, behind] = others(leader);
        cluster.lose_floor_answers_to(ahead, true);
        safety.run_until(&mut cluster, 10_000, "both follow", |cluster| {
            [ahead, behind]
                .iter()
                .all(|&id| cluster.election_state(id) == Some(ElectionState::Closed))
        });
        safety.run(&mut cluster, 100);
        cluster.halt(behind);
        let committed = cluster.offer(b"by two").expect("the publication takes it");
        // Past the leader heartbeat timeout: until then the leader counts the voter it
        // heard last, which holds no floor, and gives up at once.
        safety.run(&mut cluster, 11_000);
        assert!(cluster.commit_position(leader) >= Some(committed));
        assert!(cluster.append_position(behind) < Some(committed));
        cluster.fill(leader);
        cluster.offer(b"no room").expect("the publication takes it");
        safety.run(&mut cluster, 50);
        assert!(cluster.append_position(ahead) > cluster.append_position(leader));
        cluster.lose_image(ahead);
        cluster.offer(b"past it").expect("the publication takes it");
        safety.run(&mut cluster, 5);
        cluster.lose_floor_answers_to(ahead, false);
        for ms in 0..30_000 {
            safety.run(&mut cluster, 1);
            let member = cluster.member(leader).expect("a member");
            assert_eq!(
                member.leader_waits_on_member(),
                None,
                "seed {seed}, {ms} ms"
            );
            assert_eq!(member.role(), Role::Leader, "seed {seed}, {ms} ms");
        }
        cluster.resume(behind);
        let took = commits_without(&mut safety, &mut cluster, leader, 120_000)
            .unwrap_or_else(|| panic!("seed {seed}: the cluster is stuck"));
        println!("seed {seed}: committed again {took} ms after the voter came back");
    }
}

/// Two of three run and nobody leads: the leader gave up with no room, on the word of a
/// voter that had just stopped, and the one other that runs holds a vote floor and the
/// longest log. Returns the member without room, the one with the floor and the one that
/// is stopped.
fn nobody_leads(seed: u64) -> (Safety, Cluster, [i32; 3]) {
    let ids = [0, 1, 2];
    let mut safety = Safety::new(&ids);
    let mut cluster = Cluster::with_election(&ids, seed).expect("three members");
    safety.run_until(&mut cluster, 5_000, "a leader", |cluster| {
        cluster.leader().is_some()
    });
    let leader = cluster.leader().expect("a leader");
    let [ahead, behind] = others(leader);
    cluster.lose_floor_answers_to(ahead, true);
    safety.run_until(&mut cluster, 10_000, "both follow", |cluster| {
        [ahead, behind]
            .iter()
            .all(|&id| cluster.election_state(id) == Some(ElectionState::Closed))
    });
    safety.run(&mut cluster, 100);
    cluster.halt(behind);
    cluster.offer(b"by two").expect("the publication takes it");
    safety.run(&mut cluster, 500);
    cluster.fill(leader);
    cluster.offer(b"no room").expect("the publication takes it");
    safety.run_until(&mut cluster, 1_000, "the leader gives up", |cluster| {
        cluster.role(leader) != Some(Role::Leader)
    });
    cluster.lose_floor_answers_to(ahead, false);
    (safety, cluster, [leader, ahead, behind])
}

/// The same state with that voter stopped a moment before the disk fills: the leader
/// heard it within the leader heartbeat timeout, so it counts it among those that can
/// vote, and gives up. The one member left running that it could hand over to may hold a
/// floor, so nobody leads. No member is named, whoever leads meanwhile, and the cluster
/// commits again once the voter that was stopped runs (ADR 0201).
#[test]
fn a_leader_without_room_that_counted_a_voter_just_stopped_names_no_member() {
    for seed in 1..=3 {
        let (mut safety, mut cluster, [leader, ahead, behind]) = nobody_leads(seed);
        for ms in 0..60_000 {
            safety.run(&mut cluster, 1);
            for id in [leader, ahead] {
                let member = cluster.member(id).expect("a member");
                assert_eq!(
                    member.leader_waits_on_member(),
                    None,
                    "seed {seed}, member {id}, {ms} ms"
                );
            }
        }
        // Nobody leads, and both say which voter to start: what `cluster-no-leader` in
        // `cavalry doctor` names it from. The one has the count of
        // `cluster-recording-stopped`, and the other the gauge of `cluster.vote_floor`.
        assert_eq!(cluster.leader(), None, "seed {seed}");
        let count = |id| {
            let member = cluster.member(id).expect("a member");
            (member.leader_recordings_stopped(), member.vote_floor() >= 0)
        };
        assert_eq!(count(leader), (1, false), "seed {seed}");
        assert_eq!(count(ahead), (0, true), "seed {seed}");
        for id in [leader, ahead] {
            let member = cluster.member(id).expect("a member");
            assert_eq!(
                member.voters_silent(),
                1 << behind,
                "seed {seed}, member {id}"
            );
        }
        let show = |cluster: &Cluster, when: &str| {
            for (id, was) in [(leader, "led"), (ahead, "ahead"), (behind, "stopped")] {
                let member = cluster.member(id).expect("a member");
                println!(
                    "seed {seed}, {when}: member {id} ({was}) {:?} {:?}, term {}, append {}, \
                     commit {}, vote floor {}, gave up {}, {:?}",
                    member.role(),
                    member.election_state(),
                    member.leadership_term_id(),
                    member.append_position(),
                    member.commit_position(),
                    member.vote_floor(),
                    member.leader_recordings_stopped(),
                    member.counts()
                );
            }
        };
        show(&cluster, "before the voter comes back");
        cluster.resume(behind);
        let took = commits_without(&mut safety, &mut cluster, leader, 120_000);
        show(&cluster, "after it");
        let took = took.unwrap_or_else(|| panic!("seed {seed}: the cluster is stuck"));
        println!("seed {seed}: committed again {took} ms after the voter came back");
        // The member without room led first, to pass its log on, and gave up again.
        let member = cluster.member(leader).expect("a member");
        assert_eq!(member.counts().terms_led, 2, "seed {seed}");
        assert_eq!(member.leader_recordings_stopped(), 2, "seed {seed}");
        let other = cluster.member(ahead).expect("a member");
        assert_eq!(other.vote_floor(), -1, "seed {seed}: its floor is cleared");
    }
}

/// In that state room for the member that led elects nobody while the third voter is
/// stopped, also once it is started again: the one that holds a floor waits for every
/// voter's report. The stopped voter ends it, as the how-to says.
#[test]
fn room_for_the_member_that_led_elects_nobody_while_a_voter_is_stopped() {
    for seed in 1..=3 {
        let (mut safety, mut cluster, [leader, _, behind]) = nobody_leads(seed);
        safety.run(&mut cluster, 20_000);
        cluster.free(leader);
        safety.restart(&mut cluster, leader);
        // Past the startup canvass timeout, 60 s.
        for ms in 0..120_000 {
            safety.run(&mut cluster, 1);
            assert_eq!(cluster.leader(), None, "seed {seed}, {ms} ms");
        }
        cluster.resume(behind);
        safety.run_until(&mut cluster, 30_000, "a leader again", |cluster| {
            cluster.leader().is_some()
        });
    }
}

/// The same with that voter stopped a moment after the disk fills, so that it can hold
/// entries that the leader's own log lacks: 0 to 9 ms after, by the seed. The member
/// without room cannot win the first term then, and need not: the voter that comes back
/// has room and no floor, its log is at least the old leader's, and it is elected with
/// that member's vote. The member with the floor clears it behind that leader (ADR 0201).
#[test]
fn a_voter_that_stopped_with_more_than_the_leader_without_room_leads_once_it_is_back() {
    let mut longer = 0;
    for seed in 1..=10 {
        let ids = [0, 1, 2];
        let mut safety = Safety::new(&ids);
        let mut cluster = Cluster::with_election(&ids, seed).expect("three members");
        safety.run_until(&mut cluster, 5_000, "a leader", |cluster| {
            cluster.leader().is_some()
        });
        let leader = cluster.leader().expect("a leader");
        let [floor, back] = others(leader);
        cluster.lose_floor_answers_to(floor, true);
        safety.run_until(&mut cluster, 10_000, "each election closes", |cluster| {
            ids.iter()
                .all(|&id| cluster.election_state(id) == Some(ElectionState::Closed))
        });
        cluster
            .offer(b"by three")
            .expect("the publication takes it");
        safety.run(&mut cluster, 100);
        cluster.fill(leader);
        cluster.offer(b"no room").expect("the publication takes it");
        safety.run(&mut cluster, seed - 1);
        cluster.halt(back);
        let stopped_in = cluster.election_state(back).expect("a member");
        safety.run_until(&mut cluster, 1_000, "the leader gives up", |cluster| {
            cluster.role(leader) != Some(Role::Leader)
        });
        cluster.lose_floor_answers_to(floor, false);
        safety.run(&mut cluster, 60_000);
        assert_eq!(cluster.leader(), None, "seed {seed}: nobody leads");
        let held = [leader, floor, back].map(|id| cluster.append_position(id));
        let was_longer = held[2] > held[0];
        println!("seed {seed}: the voter stopped in {stopped_in:?}");
        cluster.resume(back);
        let took = commits_without(&mut safety, &mut cluster, leader, 120_000)
            .unwrap_or_else(|| panic!("seed {seed}: the cluster is stuck, logs {held:?}"));
        let led = [leader, floor, back].map(|id| cluster.counts(id).expect("a member").terms_led);
        for id in [leader, floor, back] {
            let member = cluster.member(id).expect("a member");
            println!(
                "seed {seed}: member {id}, term {}, began its election for cause {}, {:?}",
                member.leadership_term_id(),
                member.election_cause_code(),
                member.counts()
            );
        }
        println!(
            "seed {seed}: committed again {took} ms after the voter came back; the logs of \
             the one without room, the one with the floor and the voter ended at {held:?}, \
             and they led {led:?} terms"
        );
        if was_longer {
            longer += 1;
            assert_eq!(
                led[0], 1,
                "seed {seed}: the one without room led no second term"
            );
        }
    }
    assert!(longer > 0, "no seed stopped the voter with the longer log");
}

/// The gauge at its bound: in a cluster of the most members there can be, one that runs
/// alone names each other voter and not itself, 10 s after it began, and none before. A
/// voter that comes back is named no more, and a standby never is, since it has no vote.
#[test]
fn a_member_without_a_leader_names_every_silent_voter_of_the_largest_cluster() {
    let ids: Vec<i32> = (0..).take(MAX_MEMBERS).collect();
    let all = (1i64 << ids.len()) - 1;
    for standbys in [&[][..], &[3][..]] {
        let mut cluster = Cluster::with_standbys(&ids, standbys, 1).expect("the most members");
        let voters = standbys.iter().fold(all, |mask, &id| mask & !(1 << id));
        for &id in &ids[1..] {
            cluster.halt(id);
        }
        let silent = |cluster: &Cluster| cluster.member(0).expect("a member").voters_silent();
        for _ in 0..9_900 {
            cluster.step();
            assert_eq!(silent(&cluster), 0);
        }
        for _ in 0..200 {
            cluster.step();
        }
        assert_eq!(silent(&cluster), voters & !1);
        cluster.resume(6);
        for _ in 0..1_000 {
            cluster.step();
        }
        assert_eq!(silent(&cluster), voters & !1 & !(1 << 6));
    }
}
