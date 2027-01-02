//! The one state in which an operator starts a member on a log directory that was lost and
//! is found again, though voters were started on empty ones since
//! (`docs/how-to/run-a-cluster.md`, "After a quorum has lost its log directories", step 2;
//! ADR 0227; work item 899; CLAUDE.md, invariant 1). In the in-memory cluster.
//!
//! The state is that three things hold:
//! 1. The directory is the one of the member that led last, and no member has led since.
//! 2. That member was not started on another directory since.
//! 3. Every other voter runs, and each that was started on an empty directory holds its
//!    vote floor.
//!
//! Each round makes it: voters lose their log directories one after another beside a leader
//! that goes on committing, they hold the vote floor they took from it, and then the leader
//! loses its own. The voters that lost a directory and that leader are a quorum together.
//! In two seeds of three the emptied voters are started again while the leader is away.
//!
//! The first test holds what the page says of that state: nobody leads before the directory
//! is back, the cluster then elects, every committed entry is there, and no two logs
//! differ, after each of two changes of leader as well. The second breaks condition 2: the
//! last leader runs on an empty directory meanwhile. It shows that another leader is then
//! elected where a voter kept its log, which is why the page asks for the condition. What
//! breaking conditions 1 and 3 does is not shown here. The third is the loss itself: a term
//! is led again after its voters lost their directories, and then a member is started on a
//! found one. Committed entries are gone, and logs differ.
//!
//! Twelve cases each: three and five voters, a standby that runs or is stopped meanwhile,
//! and every other voter emptied before it held an entry, or as few as make the quorum,
//! with the voters that kept their logs up to date or behind.
//!
//! `just test` runs seeds 1 to [`COUNT`] of each case. The counts on the page are of 300,
//! and this prints them for each case, in less than a minute:
//!
//! ```text
//! FOUND_LOG_DIRECTORY_COUNT=300 cargo test --release -p cavalry-raft \
//!     --test found_log_directory -- --nocapture
//! ```
//!
//! `FOUND_LOG_DIRECTORY_FROM` names another first seed.

mod elected_cluster;

use cavalry_raft::Role;
use cavalry_raft::memory::Cluster;
use elected_cluster::settled;

/// The seeds of each case that `just test` runs.
const COUNT: u64 = 10;

/// One case of the state.
#[derive(Clone, Copy, Debug)]
struct Case {
    voters: i32,
    /// Every voter but the leader lost its directory and has no entry yet. Otherwise as
    /// few lost theirs as are a quorum with the leader, and these caught up.
    all_empty: bool,
    /// The voters that kept their logs lack the last entries that were committed.
    kept_behind: bool,
    /// The standby runs while the leader is away.
    standby_runs: bool,
}

/// What came of one case over its seeds.
#[derive(Debug, Default)]
struct Came {
    made: u64,
    /// Rounds in which a member led before the directory was back.
    led: u64,
    /// Rounds in which every member closed its election once it was back.
    settled: u64,
    /// Rounds in which a committed entry was gone.
    gone: u64,
    /// Rounds in which two logs differed.
    differ: u64,
}

fn cases() -> Vec<Case> {
    let mut all = Vec::new();
    for standby_runs in [true, false] {
        for voters in [3, 5] {
            for (all_empty, kept_behind) in [(true, false), (false, false), (false, true)] {
                all.push(Case {
                    voters,
                    all_empty,
                    kept_behind,
                    standby_runs,
                });
            }
        }
    }
    all
}

fn until(cluster: &mut Cluster, ms: u64, done: impl Fn(&Cluster) -> bool) -> bool {
    for _ in 0..ms {
        if done(cluster) {
            return true;
        }
        cluster.step();
    }
    done(cluster)
}

fn holds_floor(cluster: &Cluster, id: i32) -> bool {
    cluster.member(id).expect("a member").vote_floor() >= 0
}

/// Has a leader take `count` entries that name `tag`, waiting for one where none leads.
fn offer(cluster: &mut Cluster, tag: &str, count: u32) {
    for number in 0..count {
        for _ in 0..30_000 {
            if cluster
                .offer(format!("{tag} {number:03}").as_bytes())
                .is_ok()
            {
                break;
            }
            cluster.step();
        }
    }
}

/// The state, made.
struct Lost {
    cluster: Cluster,
    /// The member that led last, and lost its directory.
    last: i32,
    emptied: Vec<i32>,
    standby: i32,
    /// The bytes of every entry that was committed.
    committed: Vec<u8>,
}

/// Makes the state of `case`, up to the loss of the leader's directory. `None` where the
/// seed does not make it.
fn lose(case: Case, seed: u64) -> Option<Lost> {
    let (standby, all) = (case.voters, (0..=case.voters).collect::<Vec<i32>>());
    let mut cluster = Cluster::with_standbys(&all, &[standby], seed).expect("the members");
    if !until(&mut cluster, 20_000, |it| settled(it, &all)) {
        return None;
    }
    offer(&mut cluster, "early", 6);
    cluster.run_ms(1_000);
    let last = cluster.leader()?;
    let others: Vec<i32> = (0..case.voters).filter(|&id| id != last).collect();
    let count = if case.all_empty {
        others.len()
    } else {
        others.len() / 2
    };
    let (emptied, kept) = others.split_at(count);
    for &id in emptied {
        cluster.wipe(id);
        if case.all_empty {
            // It takes the leader and its floor, and is cut off before an entry comes.
            until(&mut cluster, 20_000, |it| holds_floor(it, id));
            cluster.cut_between(last, id);
        } else {
            // It catches up, and the answer that would clear its floor does not come.
            cluster.lose_floor_answers_to(id, true);
        }
        cluster.run_ms(seed * 13 % 700);
    }
    if !case.all_empty {
        until(&mut cluster, 20_000, |it| {
            emptied.iter().all(|&id| {
                holds_floor(it, id) && it.append_position(id) == it.append_position(last)
            })
        });
    }
    if case.kept_behind {
        for &id in kept {
            cluster.cut_between(last, id);
        }
    }
    for number in 0..8 {
        // Where the leader has no quorum left, these stay uncommitted.
        let _ = cluster.offer(format!("kept {number:03}").as_bytes());
        cluster.run_ms(seed * 7 % 40);
    }
    if cluster.role(last) != Some(Role::Leader)
        || !emptied.iter().all(|&id| holds_floor(&cluster, id))
        || case.all_empty
            && emptied
                .iter()
                .any(|&id| cluster.append_position(id) != Some(0))
    {
        return None;
    }
    let committed = cluster.log_to(last, cluster.commit_position(last)?);
    cluster.halt(last);
    for &id in &others {
        cluster.heal_between(last, id);
        cluster.lose_floor_answers_to(id, false);
    }
    Some(Lost {
        emptied: emptied.to_vec(),
        cluster,
        last,
        standby,
        committed,
    })
}

/// Makes `case` with `seed`, starts the last leader on the directory that was found, and
/// adds to `came` what came of it. `ran_empty`: that member ran on an empty one meanwhile.
fn round(case: Case, seed: u64, ran_empty: bool, came: &mut Came) {
    let Some(lost) = lose(case, seed) else {
        return;
    };
    let Lost {
        mut cluster,
        last,
        emptied,
        standby,
        mut committed,
    } = lost;
    came.made += 1;
    let all: Vec<i32> = (0..=case.voters).collect();
    let found = cluster.log_directory(last).expect("a member");
    if !case.standby_runs {
        cluster.halt(standby);
    }
    if ran_empty {
        cluster.wipe(last);
    }
    let away_ms = seed * 7_919
        % if seed.is_multiple_of(2) {
            3_000
        } else {
            120_000
        };
    for at in 0..away_ms {
        if cluster.leader().is_some() {
            came.led += 1;
            // What it commits has to stay from here on.
            if let Some(since) = commit_since(&mut cluster, seed) {
                committed = since;
            }
            break;
        }
        if at == away_ms / 2 && !seed.is_multiple_of(3) {
            for &id in &emptied {
                cluster.restart(id);
            }
        }
        cluster.step();
    }
    cluster.start_on(last, &found);
    if !case.standby_runs {
        cluster.run_ms(seed % 5_000);
        cluster.restart(standby);
    }
    if !until(&mut cluster, 400_000, |it| settled(it, &all)) {
        return;
    }
    came.settled += 1;
    let (gone, differ) = look(&mut cluster, &all, committed);
    came.gone += u64::from(gone);
    came.differ += u64::from(differ);
}

/// Has the leader commit entries, and returns the bytes of all it calls committed.
fn commit_since(cluster: &mut Cluster, seed: u64) -> Option<Vec<u8>> {
    offer(cluster, "since", 5);
    cluster.run_ms(200 + seed * 31 % 2_000);
    let leader = cluster.leader()?;
    Some(cluster.log_to(leader, cluster.commit_position(leader)?))
}

/// Whether a member's log differs from `leader`'s, as far as both go.
fn differs(cluster: &Cluster, all: &[i32], leader: i32) -> bool {
    all.iter().any(|&id| {
        let end = cluster
            .append_position(id)
            .min(cluster.append_position(leader))
            .expect("a member");
        cluster.log_to(id, end) != cluster.log_to(leader, end)
    })
}

/// Goes on through two changes of leader, with entries committed before each. Returns
/// whether a leader was without an entry that had been committed, `committed` and what
/// came after, and whether two logs differed.
fn look(cluster: &mut Cluster, all: &[i32], mut committed: Vec<u8>) -> (bool, bool) {
    let (mut gone, mut differ) = (false, false);
    for change in 0..2 {
        offer(cluster, &format!("later {change}"), 10);
        until(cluster, 60_000, |it| {
            let end = it.leader().and_then(|id| it.append_position(id));
            settled(it, all) && all.iter().all(|&id| it.append_position(id) == end)
        });
        let Some(leader) = cluster.leader() else {
            continue;
        };
        gone |= !cluster.log(leader).starts_with(&committed);
        differ |= differs(cluster, all, leader);
        let told = cluster.commit_position(leader).expect("a member");
        committed = cluster.log_to(leader, told);
        cluster.halt(leader);
        until(cluster, 400_000, |it| it.leader().is_some());
        cluster.restart(leader);
        until(cluster, 400_000, |it| settled(it, all));
    }
    let leader = cluster.leader();
    gone |= leader.is_none_or(|id| !cluster.log(id).starts_with(&committed));
    differ |= leader.is_some_and(|id| differs(cluster, all, id));
    (gone, differ)
}

/// What the page forbids: a term is led again once its voters lost their directories, and a
/// member is then started on a found one, which holds the entries of the first time. `None`
/// where the seed does not make it. Without `start`, the control, it runs on as it was.
fn found_too_late(voters: i32, seed: u64, start: bool) -> Option<(bool, bool)> {
    let all: Vec<i32> = (0..voters).collect();
    let mut cluster = Cluster::with_election(&all, seed).expect("the members");
    if !until(&mut cluster, 20_000, |it| settled(it, &all)) {
        return None;
    }
    offer(&mut cluster, "early", 6);
    cluster.run_ms(1_000);
    let first = cluster.leader()?;
    let others: Vec<i32> = all.iter().copied().filter(|&id| id != first).collect();
    // The voters that keep their logs are away while the rest go on to the next term.
    let (kept, rest) = others.split_at(others.len() / 2);
    for &id in kept {
        cluster.halt(id);
    }
    let of: Vec<i32> = rest.iter().copied().chain([first]).collect();
    let term = |it: &Cluster, id: i32| it.member(id).expect("a member").leadership_term_id();
    let before = term(&cluster, first);
    cluster.restart(first);
    if !until(&mut cluster, 400_000, |it| {
        settled(it, &of) && it.leader().is_some_and(|id| term(it, id) == before + 1)
    }) {
        return None;
    }
    offer(&mut cluster, "first", 8);
    cluster.run_ms(1_000);
    let found = cluster.log_directory(first)?;
    for &id in &of {
        cluster.wipe(id);
    }
    for &id in kept {
        cluster.restart(id);
    }
    if !until(&mut cluster, 400_000, |it| settled(it, &all))
        || term(&cluster, cluster.leader()?) != before + 1
        || cluster.leader() == Some(first)
    {
        return None;
    }
    let committed = commit_since(&mut cluster, seed)?;
    if start {
        cluster.start_on(first, &found);
    }
    until(&mut cluster, 400_000, |it| settled(it, &all));
    Some(look(&mut cluster, &all, committed))
}

fn setting(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .map_or(default, |value| value.parse().expect("a whole number"))
}

/// Runs `case` over the seeds, prints what came of it, and returns how many seeds and that.
fn run(case: Case, ran_empty: bool) -> (u64, Came) {
    let from = setting("FOUND_LOG_DIRECTORY_FROM", 1);
    let count = setting("FOUND_LOG_DIRECTORY_COUNT", COUNT);
    let mut came = Came::default();
    for seed in from..from + count {
        round(case, seed, ran_empty, &mut came);
    }
    println!("{case:?}, ran on an empty directory meanwhile: {ran_empty}; of {count}: {came:?}");
    assert!(
        came.made * 10 >= count * 9,
        "{case:?}: only {} of {count} seeds make the state",
        came.made
    );
    (count, came)
}

#[test]
fn the_last_leaders_directory_brings_everything_back_while_every_emptied_voter_has_its_floor() {
    for case in cases() {
        let (_, came) = run(case, false);
        assert_eq!(came.led, 0, "{case:?}: a member led without the directory");
        assert_eq!(came.settled, came.made, "{case:?}: the cluster elects");
        assert_eq!(came.gone, 0, "{case:?}: a committed entry is gone");
        assert_eq!(came.differ, 0, "{case:?}: two logs differ");
    }
}

/// Once the last leader runs on an empty directory, every voter reports and a floor
/// withholds no longer. Where a voter kept its log and is up to date, that one is elected in
/// most seeds. Where the kept ones are behind it is rare, and where nobody holds an entry
/// none was: neither is held here.
#[test]
fn another_leader_can_be_elected_once_the_last_one_ran_on_an_empty_directory() {
    for case in cases() {
        let (count, came) = run(case, true);
        if !case.all_empty && !case.kept_behind {
            assert!(
                came.led * 2 >= count,
                "{case:?}: another leader in {} of {count} alone",
                came.led
            );
        }
    }
}

/// What the page forbids a found directory for, and that the check of the first test can
/// find a loss. The control is the same history without that start, and loses nothing.
#[test]
fn a_directory_found_after_its_term_was_led_again_loses_committed_entries() {
    let from = setting("FOUND_LOG_DIRECTORY_FROM", 1);
    let count = setting("FOUND_LOG_DIRECTORY_COUNT", COUNT);
    for voters in [3, 5] {
        for start in [true, false] {
            let came: Vec<(bool, bool)> = (from..from + count)
                .filter_map(|seed| found_too_late(voters, seed, start))
                .collect();
            let gone = came.iter().filter(|it| it.0).count();
            let differ = came.iter().filter(|it| it.1).count();
            let made = came.len();
            println!(
                "{voters} voters, a term led again, a member started on a found directory: \
                 {start}; of {count}: made {made}, a committed entry gone in {gone}, logs \
                 differ in {differ}"
            );
            assert!(made > 0, "{voters} voters: no seed makes it");
            if start {
                assert!(gone > 0, "{voters} voters: no entry gone in {made}");
                assert!(differ > 0, "{voters} voters: no logs differ in {made}");
            } else {
                assert_eq!((gone, differ), (0, 0), "{voters} voters: the control");
            }
        }
    }
}

/// What the tests above rest on: a member that starts on a copy of its directory has its
/// log, its record of terms and its candidate term again, and the vote floor of a directory
/// whose last recordings were missing when it was copied.
#[test]
fn a_member_gets_the_whole_directory_back() {
    let all = [0, 1, 2];
    let mut cluster = Cluster::with_election(&all, 1).expect("the members");
    assert!(until(&mut cluster, 20_000, |it| settled(it, &all)));
    offer(&mut cluster, "early", 6);
    cluster.run_ms(1_000);
    let id = all
        .into_iter()
        .find(|&id| cluster.leader() != Some(id))
        .expect("a follower");
    let whole = cluster.log_directory(id).expect("a member");
    let had = (cluster.log(id), cluster.record_of_terms(id));
    let (record, candidate) = had.1.clone().expect("a member");
    assert!(!had.0.is_empty() && !record.is_empty() && candidate >= 0);
    cluster.wipe(id);
    assert!(cluster.log(id).is_empty());
    cluster.start_on(id, &whole);
    assert_eq!((cluster.log(id), cluster.record_of_terms(id)), had);
    cluster.step();
    assert!(!holds_floor(&cluster, id));

    cluster.delete_recordings_from(id, 0);
    let short = cluster.log_directory(id).expect("a member");
    cluster.wipe(id);
    cluster.start_on(id, &short);
    cluster.step();
    assert!(holds_floor(&cluster, id), "it takes its log for a cut one");
}
