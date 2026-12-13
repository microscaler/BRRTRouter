//! What BRRTRouter relies on in the `may` runtime, pinned so that a `may` (or `generator`) upgrade
//! that changes one of these fails here rather than in a service.
//!
//! BRRTRouter builds against `may` 0.3.51 (crates.io `generator` 0.8.13) and holds it below 0.3.52:
//! see `Cargo.toml` and <https://github.com/microscaler/BRRTRouter/issues/605>. `may` 0.3.52
//! doubles its default coroutine stack (0x1000 to 0x2000 machine words: 32 KiB to 64 KiB on a
//! 64-bit target, 16 KiB to 32 KiB on a 32-bit one) and refuses a `Builder::id` that is not a
//! worker (0.3.51 takes the number modulo the worker count); 0.3.53 adds
//! `JoinHandle::is_finished` and deprecates `is_done`. Steps 1, 4 and 5 below are the ones to
//! move when that upgrade is taken.
//!
//! One test in its own binary: `may`'s configuration is process-global, the worker count is read
//! once (when the scheduler starts) and the steps below depend on their order.

use brrtrouter::handler_stack;
use brrtrouter::runtime_config::{RuntimeConfig, DEFAULT_STACK_BYTES};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

const WORD: usize = std::mem::size_of::<usize>();
const KIB: usize = 1024;

/// The stack (bytes) of the coroutine this runs on, as `may` reports it.
fn own_stack_bytes() -> usize {
    may::coroutine::current().stack_size() * WORD
}

/// Runs `f` on a coroutine spawned the way a connection coroutine is (no stack size given, so
/// `may`'s configured size applies) and returns what it returned.
fn on_default_coroutine<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    // SAFETY (test): the closure owns what it uses and touches no thread-local storage.
    unsafe { may::coroutine::spawn(f) }
        .join()
        .expect("coroutine panicked")
}

#[test]
fn what_brrtrouter_relies_on_in_may() {
    // 1. Nobody has configured `may` yet: this is its own default, what a process gets for every
    //    coroutine spawned without a size if it never calls `RuntimeConfig::apply` (or
    //    `may::config().set_stack_size`). `may` counts in machine words: 0x1000 of them on
    //    0.3.51 (32 KiB on a 64-bit target, 16 KiB on a 32-bit one), 0x2000 from 0.3.52.
    //    BRRTRouter's services do not run on it (step 2). If this fails, `may` was upgraded:
    //    read its changelog and update the number here and in docs/stack_size.md.
    assert_eq!(
        may::config().get_stack_size(),
        0x1000,
        "may's built-in default coroutine stack, in machine words"
    );

    // 2. `BRRTR_STACK_SIZE` reaches `may`: the connection coroutines (spawned by may_minihttp's
    //    accept loop without a size) and every `go!` without one get it, not may's default.
    //    192 KiB is neither may's default nor BRRTRouter's (256 KiB).
    assert_eq!(DEFAULT_STACK_BYTES, 256 * KIB);
    // SAFETY (test): the only test in this binary, so no other thread reads the environment.
    unsafe {
        std::env::set_var("BRRTR_STACK_SIZE", "192KiB");
        std::env::set_var("BRRTR_MAY_WORKERS", "4");
        std::env::remove_var("BRRTR_TRACK_STACK_USAGE");
    }
    let config = RuntimeConfig::from_env();
    assert_eq!(config.stack_size_bytes(), 192 * KIB);
    config.apply();
    assert_eq!(may::config().get_stack_size() * WORD, 192 * KIB);
    assert_eq!(may::config().get_workers(), 4);
    assert_eq!(
        on_default_coroutine(own_stack_bytes),
        192 * KIB,
        "a coroutine spawned without a size runs on BRRTR_STACK_SIZE"
    );

    // 3. Handler coroutines carry their own size whatever `may`'s setting is: the floor of the
    //    clamp (16 KiB) and the fallback (256 KiB) are both stacks `generator` hands out as asked,
    //    and a handler-sized coroutine runs to completion on the smallest of them.
    // SAFETY (test): as above.
    unsafe {
        std::env::remove_var("BRRTR_STACK_MIN_BYTES");
        std::env::remove_var("BRRTR_STACK_MAX_BYTES");
        std::env::set_var("BRRTR_STACK_SIZE__CONTRACT_SMALL", "1K");
    }
    let floor = handler_stack::resolve("contract_small", 0);
    assert_eq!(
        floor,
        16 * KIB,
        "below the clamp: raised to the 16 KiB floor"
    );
    let fallback = handler_stack::resolve("contract_unset", 0);
    assert_eq!(fallback, handler_stack::FALLBACK);
    assert_eq!(fallback, 256 * KIB);
    for bytes in [floor, fallback] {
        // SAFETY (test): as above.
        let handle = unsafe {
            may::coroutine::Builder::new()
                .stack_size(handler_stack::words(bytes))
                .spawn(move || {
                    // A little real work on the stack: a frame with a buffer, and formatting.
                    let mut buf = [0u8; 2048];
                    for (i, b) in buf.iter_mut().enumerate() {
                        *b = (i % 251) as u8;
                    }
                    let sum: u32 = buf.iter().map(|&b| u32::from(b)).sum();
                    let text = format!("{}:{sum}", own_stack_bytes());
                    (own_stack_bytes(), text.ends_with(&sum.to_string()))
                })
        }
        .expect("spawn");
        assert_eq!(
            handle.join().expect("handler-sized coroutine"),
            (bytes, true)
        );
    }

    // 4. `Builder::id` picks the worker a coroutine starts on. may 0.3.51 takes any number modulo
    //    the worker count, so a number that is not a worker still starts the coroutine; from
    //    0.3.52 `spawn` refuses it with `InvalidInput`. may_minihttp's accept loop reduces the
    //    socket number to a worker id itself, which is right under both.
    let workers = may::config().get_workers();
    for id in [workers - 1, workers, workers * 3 + 1] {
        // SAFETY (test): as above.
        let placed = unsafe { may::coroutine::Builder::new().id(id).spawn(move || id) };
        assert_eq!(
            placed
                .expect("may 0.3.51 starts a coroutine for any id")
                .join()
                .expect("join"),
            id
        );
    }

    // 5. `JoinHandle::is_done`: false while the coroutine waits, true once it has returned,
    //    without joining. The proxy's stream supervisor polls it. (may 0.3.53 renames it
    //    `is_finished` and deprecates this name.)
    let (release, gate) = may::sync::mpsc::channel::<()>();
    // SAFETY (test): as above.
    let waiting = unsafe { may::coroutine::spawn(move || gate.recv().is_ok()) };
    std::thread::sleep(Duration::from_millis(50));
    assert!(!waiting.is_done(), "still waiting on its channel");
    release.send(()).expect("send");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !waiting.is_done() {
        assert!(Instant::now() < deadline, "coroutine did not finish");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(waiting.join().expect("join"));

    // 6. `may::sync::mpsc` between a coroutine and a thread, both directions, and
    //    `recv_timeout` (the dispatcher's handler deadline, the SSE keep-alive and the resolver
    //    wait on it): it times out near its deadline when nothing is sent, and returns a value
    //    sent while it waits.
    let (tx, rx) = may::sync::mpsc::channel::<u32>();
    let timed_out = on_default_coroutine(move || {
        let asked = Instant::now();
        let got = rx.recv_timeout(Duration::from_millis(100));
        (got, asked.elapsed(), rx)
    });
    assert_eq!(timed_out.0, Err(RecvTimeoutError::Timeout));
    assert!(
        timed_out.1 >= Duration::from_millis(100) && timed_out.1 < Duration::from_secs(2),
        "timed out after {:?}",
        timed_out.1
    );
    let rx = timed_out.2;
    // SAFETY (test): as above.
    let receiver =
        unsafe { may::coroutine::spawn(move || rx.recv_timeout(Duration::from_secs(5))) };
    std::thread::sleep(Duration::from_millis(20));
    tx.send(41)
        .expect("send from a thread to a waiting coroutine");
    assert_eq!(receiver.join().expect("join"), Ok(41));
    let (tx, rx) = may::sync::mpsc::channel::<u32>();
    // SAFETY (test): as above.
    let sender = unsafe {
        may::coroutine::spawn(move || {
            may::coroutine::sleep(Duration::from_millis(20));
            tx.send(42).is_ok()
        })
    };
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(5)),
        Ok(42),
        "a thread waiting on a coroutine's send"
    );
    assert!(sender.join().expect("join"));
}
