//! The cluster's client: one session, on a driver of its own in the test's process, so
//! that no fault of a member is a fault of the client. It offers the numbers from 0, one
//! message each, every 5 ms, and offers no number twice: a message can be lost with a
//! leader that no quorum had heard it from, and the test then knows it by its number.
//! The service beside the leader answers a number once it has read it from the committed
//! log, so an answered number is a committed one.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cavalry::{Cavalry, ClusterSession, Driver, Offer};

use super::process::lock;
use super::service::{message, number};

const PACE: Duration = Duration::from_millis(5);

#[derive(Default)]
pub struct State {
    /// When each number was offered.
    pub offered: Vec<Instant>,
    /// Each number answered, in the order of the answers.
    pub answered: Vec<(u32, Instant)>,
    /// What the client met: a session opened, closed or not opened.
    pub notes: Vec<String>,
    /// An answer that no rule allows.
    pub wrong: Vec<String>,
}

impl State {
    /// How many numbers offered after `since` were answered.
    pub fn answered_since(&self, since: Instant) -> usize {
        self.answered
            .iter()
            .rev()
            .take_while(|(n, _)| self.offered_at(*n) > since)
            .count()
    }

    fn offered_at(&self, number: u32) -> Instant {
        self.offered[usize::try_from(number).expect("a number")]
    }

    /// The longest time after `since` in which no answer came.
    pub fn longest_silence(&self, since: Instant) -> Duration {
        self.answered
            .windows(2)
            .filter(|pair| pair[1].1 > since)
            .map(|pair| pair[1].1 - pair[0].1)
            .max()
            .unwrap_or_default()
    }

    /// Notes what became of a session: the first hundred, which bounds the report.
    fn note(&mut self, note: String) {
        if self.notes.len() < 100 {
            self.notes.push(note);
        }
    }

    /// The last number offered.
    pub fn last(&self) -> Option<u32> {
        u32::try_from(self.offered.len()).ok()?.checked_sub(1)
    }
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    quiet: AtomicBool,
    state: Mutex<State>,
}

pub struct Session {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Session {
    pub fn start(dir: &Path, members: String, port: u16) -> Self {
        let shared = Arc::new(Shared::default());
        let given = Arc::clone(&shared);
        let (dir, log_dir) = (dir.join("client"), dir.join("client-log"));
        let thread = std::thread::spawn(move || {
            let driver = Driver::start(&dir, &log_dir).expect("the client's driver starts");
            let mut client = Cavalry::connect_to(&dir).expect("the client connects");
            let channel = format!("cavalry:udp?endpoint=127.0.0.1:{port}");
            while !given.stop.load(Ordering::Acquire) {
                let note = match client.connect_cluster(&members, &channel) {
                    Ok(session) => {
                        lock(&given.state).note(format!(
                            "session {} opened by member {} in term {}",
                            session.session_id(),
                            session.leader_member_id(),
                            session.leadership_term_id()
                        ));
                        serve(session, &given)
                    }
                    Err(error) => {
                        // Not at once again: a refusal may come back in no time.
                        std::thread::sleep(Duration::from_millis(100));
                        format!("no session: {error}")
                    }
                };
                lock(&given.state).note(note);
                if client.is_closed() {
                    let why = "the client closed, and offers nothing more".to_owned();
                    lock(&given.state).note(why);
                    break;
                }
            }
            let _ = client.close();
            let _ = driver.close();
        });
        Self {
            shared,
            thread: Some(thread),
        }
    }

    /// Hands `look` what the client has seen so far.
    pub fn state<T>(&self, look: impl FnOnce(&State) -> T) -> T {
        look(&lock(&self.shared.state))
    }

    /// Offers nothing more. The session stays open.
    pub fn quiet(&self) {
        self.shared.quiet.store(true, Ordering::Release);
        // Past the offer that may be in hand.
        std::thread::sleep(PACE * 4);
    }

    pub fn end(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
            && !std::thread::panicking()
        {
            panic!("the client's thread panicked");
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.end();
    }
}

/// One session's life: why it ended.
fn serve(mut session: ClusterSession, shared: &Shared) -> String {
    let id = session.session_id();
    let mut due = Instant::now();
    let ended = loop {
        if shared.stop.load(Ordering::Acquire) {
            break "closed by the test".to_owned();
        }
        let polled = session.poll(
            |answer, _| {
                let mut state = lock(&shared.state);
                match number(answer) {
                    Some(n) if usize::try_from(n).is_ok_and(|n| n < state.offered.len()) => {
                        if state.answered.last().is_some_and(|(last, _)| *last >= n) {
                            let last = state.answered.last().map(|(last, _)| *last);
                            state.wrong.push(format!("{n} was answered after {last:?}"));
                        }
                        state.answered.push((n, Instant::now()));
                    }
                    _ => state
                        .wrong
                        .push(format!("an answer nobody asked for: {answer:?}")),
                }
            },
            64,
        );
        if let Err(fault) = polled {
            break format!("its poll stopped: {fault}");
        }
        if let Some(why) = session.closed() {
            break format!("closed: {why}");
        }
        if !shared.quiet.load(Ordering::Acquire) && Instant::now() >= due {
            // The number is counted before it is offered, under one lock, so that no
            // answer comes to a number that was not offered.
            let mut state = lock(&shared.state);
            let next = u32::try_from(state.offered.len()).expect("a number");
            match session.offer(&message(next)) {
                Ok(_) => {
                    state.offered.push(Instant::now());
                    due = Instant::now() + PACE;
                }
                Err(Offer::NotConnected | Offer::BackPressured | Offer::AdminAction) => {}
                Err(refused) => break format!("an offer was refused: {}", refused.reason()),
            }
        }
        std::thread::sleep(Duration::from_micros(500));
    };
    let _ = session.close();
    format!("session {id} {ended}")
}
