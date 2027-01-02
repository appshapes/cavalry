//! QA's scenes for work item 943. Not for the repository.
use cavalry_raft::ElectionState;
use cavalry_raft::memory::Cluster;

fn settled(c: &Cluster, ids: &[i32]) -> bool {
    c.leader().is_some_and(|l| ids.contains(&l) && ids.iter().all(|&id| {
        let m = c.member(id).expect("a member");
        m.election_state() == ElectionState::Closed && m.leader_member_id() == l
    }))
}
fn up(ids: &[i32], seed: u64) -> (Cluster, i32) {
    let mut c = Cluster::with_election(ids, seed).expect("voters");
    for _ in 0..20_000 { c.step(); if settled(&c, ids) { break; } }
    c.offer(b"early").expect("a leader");
    c.run_ms(1_000);
    let l = c.leader().expect("a leader");
    (c, l)
}
fn wait(c: &mut Cluster, ids: &[i32], most: u64) -> Option<i64> {
    let from = c.time_ms();
    for _ in 0..most { c.step(); if settled(c, ids) { return Some(c.time_ms() - from); } }
    None
}
fn line(name: &str, mut v: Vec<Option<i64>>) {
    let n = v.len();
    let none = v.iter().filter(|x| x.is_none()).count();
    v.retain(Option::is_some);
    let mut v: Vec<i64> = v.into_iter().flatten().collect();
    v.sort_unstable();
    let at = |q: f64| v.get(((v.len() as f64 - 1.0) * q) as usize).copied().unwrap_or(-1);
    println!("{name}: {none} of {n} none; p50 {} p90 {} p99 {} max {}", at(0.5), at(0.9), at(0.99), at(1.0));
}
const N: u64 = 1_500;

/// A leader dies and the others hold logs of different lengths; nothing of them is evened.
#[test]
fn e_uneven() {
    for voters in [4, 5, 6, 7_i32] {
        for delay in [0, 20] {
            for together in [false, true] {
            let ids: Vec<i32> = (0..voters).collect();
            let (mut uneven, mut against, mut not_longest) = (0, 0, 0);
            let out = (1..=N).map(|seed| {
                let (mut c, l) = up(&ids, seed);
                let rest: Vec<i32> = ids.iter().copied().filter(|&i| i != l).collect();
                // All but one, two or three lose the last entries of the leader.
                let ahead = 1 + (seed as usize) % 3;
                if delay > 0 { c.set_delivery(0, delay); }
                for (k, &f) in rest.iter().enumerate() {
                    if k >= ahead { c.cut_between(l, f); if !together { c.offer(b"step").expect("room"); c.run_ms(3); } }
                }
                for _ in 0..3 { c.offer(b"last").expect("room"); }
                c.run_ms(300);
                c.halt(l);
                let ends: Vec<i64> = rest.iter().map(|&f| c.append_position(f).expect("end")).collect();
                let most = *ends.iter().max().expect("one");
                if ends.iter().any(|&e| e != ends[0]) { uneven += 1; }
                let before: u64 = rest.iter().map(|&f| c.counts(f).expect("m").votes_against).sum();
                let out = wait(&mut c, &rest, 90_000);
                let after: u64 = rest.iter().map(|&f| c.counts(f).expect("m").votes_against).sum();
                if after > before { against += 1; }
                if let Some(w) = c.leader() { if ends[rest.iter().position(|&r| r == w).expect("w")] < most { not_longest += 1; } }
                out
            }).collect();
            line(&format!("uneven {voters} voters, {delay} ms late, together {together}"), out);
            println!("   {voters} {delay} {together}: uneven in {uneven}, a vote against in {against}, a shorter log led in {not_longest}");
        }}
    }
}

/// The leader with the longest log is stopped and is back as the others vote, while one or
/// two others hold a vote floor, and while `away` more voters are stopped.
#[test]
fn f_floor() {
    for (voters, floors, away) in [(3, 1, 0), (5, 1, 0), (5, 2, 0), (5, 1, 1), (4, 1, 0), (5, 0, 0), (4, 0, 0)] {
        for delay in [0, 20, 200] {
            let ids: Vec<i32> = (0..voters).collect();
            let (mut made, mut floors_then, mut gone) = (0, 0, 0);
            let out: Vec<Option<i64>> = (1..=600_u64).filter_map(|seed| {
                let (mut c, l) = up(&ids, seed);
                for n in 0..20 { c.offer(format!("old {n}").as_bytes()).expect("room"); }
                c.run_ms(1_000);
                let rest: Vec<i32> = ids.iter().copied().filter(|&i| i != l).collect();
                c.set_replay_rate(1);
                for &f in rest.iter().take(floors) { c.wipe(f); }
                let mut n = 0;
                while n < 30_000 && !rest.iter().take(floors).all(|&f| c.member(f).expect("m").vote_floor() >= 0) { c.step(); n += 1; }
                if n == 30_000 { return None; }
                made += 1;
                let told = c.commit_position(l).expect("l");
                let committed = c.log_to(l, told);
                for &f in &rest { c.cut_between(l, f); }
                for _ in 0..3 { c.offer(b"alone").expect("room"); }
                c.run_ms(5);
                c.halt(l);
                for &f in rest.iter().rev().take(away) { c.halt(f); }
                if delay > 0 { c.set_delivery(0, delay); }
                c.run_ms(9_500 + (seed * 7) % 1_700);
                for &f in &rest { c.heal_between(l, f); }
                c.restart(l); c.resume(l);
                if rest.iter().take(floors).any(|&f| c.member(f).expect("m").vote_floor() >= 0) { floors_then += 1; }
                let run: Vec<i32> = ids.iter().copied().filter(|i| !rest.iter().rev().take(away).any(|a| a == i)).collect();
                let out = wait(&mut c, &run, 150_000);
                if let Some(w) = c.leader() { if !c.log(w).starts_with(&committed) { gone += 1; } }
                Some(out)
            }).collect();
            line(&format!("floor {voters} voters, {floors} with a floor, {away} stopped, {delay} ms late"), out);
            println!("   made {made}, a floor held when the leader was back {floors_then}, a committed entry gone {gone}");
        }
    }
}
