#[allow(dead_code)]
pub mod temp_files {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;
    use std::time::{SystemTime, UNIX_EPOCH};

    // Global counter and lock for thread-safe temporary file creation
    static TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);
    static TEMP_LOCK: Mutex<()> = Mutex::new(());

    /// Creates a temporary file with guaranteed unique name to prevent race conditions
    pub fn create_temp_spec(content: &str, ext: &str) -> PathBuf {
        let _lock = TEMP_LOCK.lock().unwrap();
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let path = std::env::temp_dir().join(format!(
            "brrt_test_{}_{}_{}.{}",
            std::process::id(),
            counter,
            nanos,
            ext
        ));

        std::fs::write(&path, content).unwrap();
        path
    }

    /// Creates a temporary file with default yaml extension
    pub fn create_temp_yaml(content: &str) -> PathBuf {
        create_temp_spec(content, "yaml")
    }

    /// Creates a temporary file with json extension
    pub fn create_temp_json(content: &str) -> PathBuf {
        create_temp_spec(content, "json")
    }

    /// Cleanup temporary files (best effort)
    pub fn cleanup_temp_files(paths: &[PathBuf]) {
        for path in paths {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// The coroutine runtime for tests that start a server in the test process.
#[allow(dead_code)]
pub mod runtime {
    use std::io::Write;
    use std::sync::Once;
    use std::time::Duration;

    /// Coroutine stack for servers under test, in bytes.
    ///
    /// Not the 256 KiB a release service defaults to: a debug build of the request path
    /// (`AppService::serve` through validation into a typed handler) needs more than that on
    /// aarch64 macOS, where the connection coroutine overflowed its stack and the request was
    /// never answered. Stacks are mapped lazily, so the size costs nothing that is not used.
    /// `brrtrouter::test_support` uses the same size for `TestApp`.
    pub const TEST_STACK_BYTES: usize = 2 * 1024 * 1024;

    /// How long a test binary may run before [`init`]'s watchdog ends it
    /// (`BRRTR_TEST_WATCHDOG_SECS` overrides; `0` turns it off).
    pub const WATCHDOG_SECS: u64 = 300;

    static WATCHDOG: Once = Once::new();

    /// Sets the stack size for the coroutines started from here on (`BRRTR_STACK_SIZE` and
    /// `may`'s own setting, which the fixtures read), and arms the watchdog once per process.
    ///
    /// Call it at the top of every fixture that starts a server, in place of setting a stack
    /// size by hand.
    pub fn init() {
        std::env::set_var("BRRTR_STACK_SIZE", TEST_STACK_BYTES.to_string());
        may::config().set_stack_size(TEST_STACK_BYTES / std::mem::size_of::<usize>());
        WATCHDOG.call_once(watchdog);
    }

    /// A server coroutine that dies (a stack overflow, a deadlock) leaves its request
    /// unanswered, and stopping that server then waits for ever: under `cargo test` one such
    /// test used to hang the whole run. The watchdog ends the process instead, with a message,
    /// so the run fails and moves on. (nextest has its own per-test timeout; this covers the
    /// plain test harness, where every test of a binary shares one process.)
    fn watchdog() {
        let secs = std::env::var("BRRTR_TEST_WATCHDOG_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(WATCHDOG_SECS);
        if secs == 0 {
            return;
        }
        let spawned = std::thread::Builder::new()
            .name("test-watchdog".into())
            .spawn(move || {
                std::thread::sleep(Duration::from_secs(secs));
                // Written to the descriptor, not with `eprintln!`: the test harness captures
                // that, and the capture is lost when the process exits here.
                let _ = writeln!(
                    std::io::stderr().lock(),
                    "test watchdog: this test binary has run for {secs} s; a server under test \
                     is stuck (a request was never answered, or a server did not stop). \
                     Exiting with failure instead of hanging the run. \
                     Set BRRTR_TEST_WATCHDOG_SECS to change the limit."
                );
                std::process::exit(124);
            });
        if let Err(e) = spawned {
            eprintln!("test watchdog not started: {e}");
        }
    }
}

#[allow(dead_code)]
pub mod test_server {
    /// Configures the coroutine runtime for a server under test (see [`super::runtime::init`]).
    pub fn setup_may_runtime() {
        super::runtime::init();
    }
}

/// HTTP helpers for pet_store Docker E2E tests (same harness as `curl_integration_tests`).
pub mod pet_store_e2e;

#[allow(dead_code)]
pub mod http {
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpStream};
    use std::process::Command;
    use std::time::{Duration, Instant};

    /// Send a raw HTTP request string and return the full raw HTTP response as String.
    /// Reads headers fully, honors Content-Length for the body, and falls back
    /// to read-until-timeout when no length is provided. Includes brief retries
    /// on timeouts to avoid truncation in CI/virtualized environments.
    pub fn send_request(addr: &SocketAddr, req: &str) -> String {
        let mut stream = TcpStream::connect(addr).unwrap();
        stream.write_all(req.as_bytes()).unwrap();
        let timeout_ms: u64 = if std::env::var("ACT").is_ok() {
            1500
        } else {
            500
        };
        stream
            .set_read_timeout(Some(Duration::from_millis(timeout_ms)))
            .unwrap();

        // Read headers first
        let mut buf = Vec::new();
        let mut header_end = None;
        for _ in 0..10 {
            let mut tmp = [0u8; 1024];
            match stream.read(&mut tmp) {
                Ok(0) => break,
                Ok(n) => {
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        header_end = Some(pos + 4);
                        break;
                    }
                }
                Err(ref e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
                Err(e) => panic!("read error: {e:?}"),
            }
        }

        let header_end = header_end.unwrap_or(buf.len());
        let headers = String::from_utf8_lossy(&buf[..header_end]);
        let content_length = headers
            .lines()
            .find_map(|l| l.split_once(':'))
            .filter(|(n, _)| n.eq_ignore_ascii_case("content-length"))
            .and_then(|(_, v)| v.trim().parse::<usize>().ok());

        if let Some(clen) = content_length {
            let mut body_len = buf.len().saturating_sub(header_end);
            while body_len < clen {
                let mut tmp = [0u8; 4096];
                match stream.read(&mut tmp) {
                    Ok(0) => break,
                    Ok(n) => {
                        buf.extend_from_slice(&tmp[..n]);
                        body_len += n;
                    }
                    Err(ref e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            || e.kind() == std::io::ErrorKind::TimedOut =>
                    {
                        std::thread::sleep(Duration::from_millis(50));
                        continue;
                    }
                    Err(e) => panic!("read error: {e:?}"),
                }
            }
        } else {
            for _ in 0..10 {
                let mut tmp = [0u8; 4096];
                match stream.read(&mut tmp) {
                    Ok(0) => break,
                    Ok(n) => buf.extend_from_slice(&tmp[..n]),
                    Err(ref e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            || e.kind() == std::io::ErrorKind::TimedOut =>
                    {
                        break;
                    }
                    Err(e) => panic!("read error: {e:?}"),
                }
            }
        }

        String::from_utf8_lossy(&buf).to_string()
    }

    /// Wait until an HTTP GET to `path` returns 200 OK, or timeout elapses.
    /// Returns Ok(()) on readiness; Err(message) on timeout (and best-effort logs if `container_id` is provided).
    pub fn wait_for_http_200(
        addr: &SocketAddr,
        path: &str,
        timeout: Duration,
        container_id: Option<&str>,
    ) -> Result<(), String> {
        let deadline = Instant::now() + timeout;
        let request_line = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n");
        loop {
            if Instant::now() > deadline {
                if let Some(id) = container_id {
                    let _ = Command::new("docker")
                        .args(["logs", "--tail", "200", id])
                        .status();
                }
                return Err(format!(
                    "service did not become ready at {path} within {timeout:?}"
                ));
            }
            if let Ok(mut s) = TcpStream::connect(addr) {
                let _ = s.set_read_timeout(Some(Duration::from_millis(250)));
                let _ = s.write_all(request_line.as_bytes());
                let mut buf = [0u8; 256];
                if let Ok(n) = s.read(&mut buf) {
                    if n > 0 {
                        let head = String::from_utf8_lossy(&buf[..n]);
                        if head.starts_with("HTTP/1.1 200") || head.starts_with("HTTP/1.0 200") {
                            return Ok(());
                        }
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}
