//! QA 2: a client is closed while its publication stands in a claim, and the claim is
//! committed 3 s later. The handles outlive their client (`spec/c-abi.md`, "Lifetimes").
use std::path::PathBuf;
use std::time::{Duration, Instant};

use cavalry_client::Cavalry;
use cavalry_driver::Driver;

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scene(exclusive: bool) {
    let dir = Dir(std::env::temp_dir().join(format!("cavalry-qa2-{}-{exclusive}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    let driver = Driver::start(&dir.0, dir.0.join("log")).expect("the driver starts");
    let mut reading = Cavalry::connect_to(&dir.0).expect("connects");
    let mut writing = Cavalry::connect_to(&dir.0).expect("connects");
    let mut p = if exclusive {
        writing.add_exclusive_publication("cavalry:ipc", 9).expect("added")
    } else {
        writing.add_publication("cavalry:ipc", 9).expect("added")
    };
    let mut reader = reading.add_subscription("cavalry:ipc", 9).expect("added");
    let begin = Instant::now();
    while reader.image_count() == 0 || p.offer(&[1; 8]).is_err() {
        reader.poll(|_, _| {}, 0).expect("polls");
        assert!(begin.elapsed() < Duration::from_secs(10), "no stream");
    }
    let mut claim = p.try_claim(64).expect("claims");
    writing.close().expect("closes");
    let closed = Instant::now();
    let (mut got, mut faults, mut gone, mut told) = (Vec::new(), Vec::new(), None, None);
    let mut claim = Some({ claim.body().fill(0xEE); claim });
    while closed.elapsed() < Duration::from_secs(9) {
        if let Err(fault) = reader.poll(|body, _| got.push(body.to_vec()), 16) {
            faults.push(format!("{fault:?}"));
        }
        if gone.is_none() && reader.image_count() == 0 {
            gone = Some(closed.elapsed());
        }
        if claim.is_some() && closed.elapsed() >= Duration::from_secs(3) {
            told = claim.take().map(|claim| claim.commit());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let delivered = got.iter().any(|body| body[..] == [0xEE; 64]);
    println!("qa2 exclusive {exclusive}: told {told:?}, delivered {delivered}, image gone after {gone:?}, faults {faults:?}");
    drop(claim);
    drop((reader, p));
    driver.close().expect("closes");
    assert!(delivered || !faults.is_empty(), "told a position, not delivered, and nobody was told");
}

#[test]
fn qa2_exclusive() {
    scene(true);
}

#[test]
fn qa2_shared() {
    scene(false);
}
