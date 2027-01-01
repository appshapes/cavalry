//! What an operator learns of a message that a subscriber's assembler dropped, from the
//! counters file alone (ADR 0200; invariant 4): `cavalry doctor` names the client, the
//! reason and the stream while the client runs, and nothing once it has closed.

use std::time::{Duration, Instant};

use cavalry::doctor::{Level, examine};
use cavalry::{AssemblyFault, Cavalry, Driver, FragmentAssembler, Offer};

fn until(what: &str, mut step: impl FnMut() -> bool) {
    let began = Instant::now();
    while !step() {
        assert!(began.elapsed() < Duration::from_secs(20), "{what}");
        std::thread::yield_now();
    }
}

#[test]
fn doctor_names_the_client_the_reason_and_the_stream_of_a_dropped_message() {
    let dir = std::env::temp_dir().join(format!("cavalry-dropped-messages-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let driver = Driver::start(&dir, dir.join("log")).expect("the driver starts");
    let mut client = Cavalry::connect_to(&dir).expect("connects");
    let mut subscription = client.add_subscription("cavalry:ipc", 1001).expect("added");
    let mut publication = client.add_publication("cavalry:ipc", 1001).expect("added");
    let body = vec![7u8; 4 * publication.max_payload_length()];
    until("the offer goes through", || {
        match publication.offer(&body) {
            Ok(_) => true,
            Err(Offer::NotConnected | Offer::BackPressured | Offer::AdminAction) => false,
            Err(other) => panic!("{other}"),
        }
    });
    // The program's mistake: one fragment of the message goes to a poll of the
    // subscription's own.
    let mut assembler = FragmentAssembler::new();
    until("the first fragment is read", || {
        assembler.poll(&mut subscription, |_, _| panic!("not whole"), 1) == Ok(1)
    });
    assert_eq!(subscription.poll(|_, _| {}, 1), Ok(1));
    assert!(matches!(
        assembler.poll(&mut subscription, |_, _| panic!("not whole"), 64),
        Err(AssemblyFault::MessageDropped {
            reason: AssemblyFault::CUT_SHORT,
            ..
        })
    ));

    let said = || -> Vec<(Level, String)> {
        let found = examine(&dir).findings.into_iter();
        found
            .filter(|finding| finding.check == "client.dropped_message_reports")
            .map(|finding| (finding.level, finding.message))
            .collect()
    };
    until("doctor finds the report", || !said().is_empty());
    let found = said();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].0, Level::Warn);
    let begins = format!(
        "client {}'s client.dropped_message_reports is 1 for cut-short, the first on stream 1001: ",
        client.client_id()
    );
    assert!(found[0].1.starts_with(&begins), "{}", found[0].1);

    client.close().expect("closes");
    until("the count goes with the client", || said().is_empty());
    driver.close().expect("the driver closes");
    let _ = std::fs::remove_dir_all(&dir);
}
