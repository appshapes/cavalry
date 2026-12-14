//! An image the driver could not make, through the C ABI against a driver in the
//! process (`spec/c-abi.md`, "Error codes"; `spec/client-protocol.md`, "An image the
//! driver could not make"; ADR 0190): with the driver's images registry at its 2,048,
//! the next image of a subscription is refused, the subscription's next poll is −1 with
//! `CAVALRY_ERR_FAULT_IMAGE_REFUSED`, `cavalry_subscription_fault` gives 123, session 0
//! and no position, and the subscription and the client go on.
//!
//! The registry fills as in cavalry-client's test of the same: 4 exclusive publications
//! times 512 subscriptions, 511 of them a filler's, a client that writes its commands to
//! the ring and maps no image.

use std::ffi::{CStr, CString, c_void};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use cavalry_driver::{Driver, spec};
use cavalry_ffi::*;
use cavalry_proto::client_protocol::Command;
use cavalry_shm::command_ring::CommandRing;

struct TestDir(PathBuf);

impl TestDir {
    fn new(test: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("cavalry-ffi-refused-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        let _ = std::fs::remove_dir_all(path.with_extension("log"));
        TestDir(path)
    }
    fn path(&self) -> &Path {
        &self.0
    }
    fn log_dir(&self) -> PathBuf {
        self.0.with_extension("log")
    }
    fn c_string(&self) -> CString {
        CString::new(self.0.to_str().expect("a UTF-8 temp dir")).expect("no NUL")
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        let _ = std::fs::remove_dir_all(self.log_dir());
    }
}

const STREAM_ID: i32 = 1602;
const SUBSCRIPTIONS: usize = spec::MAX_SUBSCRIPTIONS / 2;
const PUBLICATIONS: usize = spec::MAX_IMAGES / SUBSCRIPTIONS;
const WAIT: Duration = Duration::from_secs(20);

fn errmsg() -> String {
    // SAFETY: the message is NUL-terminated and valid until the next failing call.
    unsafe { CStr::from_ptr(cavalry_errmsg()) }
        .to_str()
        .expect("UTF-8")
        .to_string()
}

/// The filler: subscriptions added by writing to the command ring, kept alive by a
/// thread of its own until it is dropped.
struct Filler {
    stop: Arc<AtomicBool>,
    keepalive: Option<std::thread::JoinHandle<()>>,
}

impl Filler {
    fn subscribe(dir: &Path, subscriptions: usize) -> Self {
        let ring = CommandRing::open(dir, true).expect("the ring opens");
        let mut producer = ring.producer(spec::DRIVER_TIMEOUT).expect("a producer");
        let client_id = producer.next_correlation_id();
        let mut buffer = vec![0u8; 256];
        for _ in 0..subscriptions {
            let command = Command::AddSubscription {
                client_id,
                correlation_id: producer.next_correlation_id(),
                stream_id: STREAM_ID,
                channel: b"cavalry:ipc",
            };
            let length = command.write(&mut buffer).expect("encodes");
            producer
                .write(
                    command.command_type() as i32,
                    &buffer[..length],
                    now_nanos(),
                )
                .expect("written");
        }
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let keepalive = std::thread::spawn(move || {
            while !stopped.load(Ordering::Acquire) {
                let command = Command::ClientKeepalive {
                    client_id,
                    correlation_id: producer.next_correlation_id(),
                };
                let length = command.write(&mut buffer).expect("encodes");
                let _ = producer.write(
                    command.command_type() as i32,
                    &buffer[..length],
                    now_nanos(),
                );
                std::thread::sleep(Duration::from_millis(200));
            }
        });
        Self {
            stop,
            keepalive: Some(keepalive),
        }
    }
}

impl Drop for Filler {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(keepalive) = self.keepalive.take() {
            let _ = keepalive.join();
        }
    }
}

fn now_nanos() -> i64 {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos()),
    )
    .unwrap_or(i64::MAX)
}

unsafe extern "C" fn count(
    clientd: *mut c_void,
    _buffer: *const u8,
    _length: usize,
    _header: *const cavalry_header_t,
) {
    // SAFETY: the test passes a `usize`.
    unsafe { *clientd.cast::<usize>() += 1 };
}

#[test]
fn an_image_past_the_images_registry_is_code_123_on_its_subscriptions_poll() {
    const {
        assert!(PUBLICATIONS * SUBSCRIPTIONS == spec::MAX_IMAGES);
    }
    let dir = TestDir::new("past-the-registry");
    let driver = Driver::start(dir.path(), dir.log_dir()).expect("the driver");
    let dir_c = dir.c_string();
    let channel = c"cavalry:ipc";
    let filler = Filler::subscribe(dir.path(), SUBSCRIPTIONS - 1);
    // SAFETY: the ABI's conventions, held by this test.
    unsafe {
        let mut context = ptr::null_mut();
        assert_eq!(cavalry_context_init_v(&mut context, CAVALRY_ABI_VERSION), 0);
        assert_eq!(cavalry_context_set_dir(context, dir_c.as_ptr()), 0);
        let mut client = ptr::null_mut();
        assert_eq!(cavalry_init(&mut client, context), 0, "{}", errmsg());
        let mut publications = Vec::new();
        for _ in 0..PUBLICATIONS {
            let mut publication = ptr::null_mut();
            assert_eq!(
                cavalry_add_exclusive_publication(
                    &mut publication,
                    client,
                    channel.as_ptr(),
                    STREAM_ID
                ),
                0,
                "{}",
                errmsg()
            );
            publications.push(publication);
        }
        let mut subscription = ptr::null_mut();
        assert_eq!(
            cavalry_add_subscription(&mut subscription, client, channel.as_ptr(), STREAM_ID),
            0,
            "{}",
            errmsg()
        );
        let mut counted = 0usize;
        let deadline = Instant::now() + WAIT;
        while cavalry_subscription_image_count(subscription) < PUBLICATIONS as i32 {
            assert!(
                cavalry_subscription_poll(subscription, Some(count), (&raw mut counted).cast(), 16)
                    >= 0,
                "{}",
                errmsg()
            );
            assert!(Instant::now() < deadline, "the images never joined");
            std::thread::sleep(Duration::from_millis(1));
        }

        // The fifth publication's image does not fit: −1 with code 123 at the next
        // poll, and the fault's fields say so.
        let mut fifth = ptr::null_mut();
        assert_eq!(
            cavalry_add_exclusive_publication(&mut fifth, client, channel.as_ptr(), STREAM_ID),
            0,
            "{}",
            errmsg()
        );
        let deadline = Instant::now() + WAIT;
        loop {
            let polled =
                cavalry_subscription_poll(subscription, Some(count), (&raw mut counted).cast(), 16);
            if polled == -1 {
                break;
            }
            assert_eq!(polled, 0, "nothing was published");
            assert!(Instant::now() < deadline, "no refusal reported");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(
            cavalry_errcode(),
            CAVALRY_ERR_FAULT_IMAGE_REFUSED,
            "{}",
            errmsg()
        );
        let message = errmsg();
        assert!(
            message.contains("1 of this subscription's images"),
            "{message}"
        );
        assert!(
            message.ends_with(concat!(
                "see ",
                cavalry_proto::doc_url!(
                    "reference/client-protocol",
                    "an-image-the-driver-could-not-make"
                )
            )),
            "{message}"
        );
        let mut fault = std::mem::zeroed::<cavalry_fault_t>();
        assert_eq!(cavalry_subscription_fault(subscription, &mut fault), 0);
        assert_eq!(
            (fault.code, fault.session_id, fault.position),
            (CAVALRY_ERR_FAULT_IMAGE_REFUSED, 0, CAVALRY_NULL_POSITION)
        );

        // The subscription and the client go on: a message on the first publication
        // arrives through the images the subscription holds.
        let deadline = Instant::now() + WAIT;
        loop {
            let offered = cavalry_publication_offer(publications[0], b"after".as_ptr(), 5);
            if offered >= 0 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the offer never got through: {offered}"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        let deadline = Instant::now() + WAIT;
        while counted == 0 {
            assert!(
                cavalry_subscription_poll(subscription, Some(count), (&raw mut counted).cast(), 16)
                    >= 0,
                "{}",
                errmsg()
            );
            assert!(Instant::now() < deadline, "the message never arrived");
        }
        assert_eq!(counted, 1);
        let mut fault = std::mem::zeroed::<cavalry_fault_t>();
        assert_eq!(cavalry_subscription_fault(subscription, &mut fault), 0);
        assert_eq!(fault.code, 0, "the last poll returned a count");
        assert!(!cavalry_subscription_is_closed(subscription));

        assert_eq!(cavalry_publication_close(fifth), 0);
        for publication in publications {
            assert_eq!(cavalry_publication_close(publication), 0);
        }
        assert_eq!(cavalry_subscription_close(subscription), 0);
        assert_eq!(cavalry_close(client), 0);
        assert_eq!(cavalry_context_close(context), 0);
    }
    drop(filler);
    driver.close().expect("the driver closes");
}
