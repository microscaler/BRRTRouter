# JSF request path — Build Board

**Theme:** Epic 17  
**Testing:** [`TESTING_STANDARD.md`](TESTING_STANDARD.md)

## Budget ledger (`get_pet`)

Allocations per request for the three telemetry configurations; bytes, latency, throughput and RSS for telemetry off.
Allocations and bytes are the Linux x86-64 counts CI measures (macOS: one more allocation per request under OTLP,
and a few bytes fewer). µs per request, requests per second and peak RSS are from `scripts/perf-before-after.sh` on
one 18-core Apple-silicon Mac. The load test is probably limited by the load generator on that machine (the three
telemetry configurations give the same req/s) and moves with whatever else the machine is doing: 134,000 req/s on a
quiet day, 113,000 with a mail client busy, ±5 % between rounds. So each row gives its own "before" from the same
run where the day differs, and the req/s column can show a large regression, not a gain.

| After | Allocs off | OTLP | JSON log | Bytes/req | µs/req | req/s | Peak RSS | PR |
|-------|-----------:|-----:|---------:|----------:|-------:|------:|---------:|----|
| baseline `f42b6ba` (17.1) | 129 | 181 | 264 | 11,370 | 28.9 | 134,000 | 102 MiB | [#601](https://github.com/microscaler/BRRTRouter/pull/601) |
| 17.2 CORS | 115 | 167 | 250 | 10,647 | 28.9 (29.1 before, same run) | 112,000 (113,000 before, same run) | 103 MiB | [#602](https://github.com/microscaler/BRRTRouter/pull/602) |
| 17.3 after-hook copy | 103 | 155 | 238 | 10,327 | 29.1 (29.0 before, same run) | 130,500 (128,400 before, same run) | 103 MiB | [#603](https://github.com/microscaler/BRRTRouter/pull/603) |
| 17.4.1 pins, `SharedStr`, migration surface (no change intended) | 103 | 155 | 238 | 10,327 | 27.7 (27.3 before, same run) | 123,900 (122,600 before, same run) | 103 MiB | [#613](https://github.com/microscaler/BRRTRouter/pull/613) |
| 17.4.2 shared values (breaking), header values in one buffer | 74 | 126 | 209 | 10,019 | 28.1 (28.0 before, same run) | 133,800 (134,600 before, same run; a second run: 134,400 against 134,500) | 96 MiB (103 before) | [#614](https://github.com/microscaler/BRRTRouter/pull/614) |

Each story appends a row.

Not a row, because nothing moved: [#589](https://github.com/microscaler/BRRTRouter/pull/589) (`generator` 0.8.13 from
crates.io, `may_minihttp` `2ea51c8`, `may` still 0.3.51) measured the same counts, bytes and latency as 17.3. `may`
0.3.53 would add one allocation and 112 bytes to every request (a slot per wait in the runtime) and about 5 % to the
latency; it is on hold, see [#605](https://github.com/microscaler/BRRTRouter/issues/605).

## Story index

| ID | Title | Wave | Status | GitHub |
|----|--------|------|--------|--------|
| Epic 17 | Allocation-free request path | — | in progress | [#590](https://github.com/microscaler/BRRTRouter/issues/590) |
| 17.1 | Allocation budget gate and trustworthy measurement | 0 | done | [#591](https://github.com/microscaler/BRRTRouter/issues/591) |
| 17.2 | CORS response headers without per-request allocation | 1 | done: CORS 20 to 6; the target of 2 moves to 17.4 | [#592](https://github.com/microscaler/BRRTRouter/issues/592) |
| 17.3 | No request copy for the after hooks | 1 | done: copy 16 to 4; 0 needs a shared request head (17.4) | [#593](https://github.com/microscaler/BRRTRouter/issues/593) |
| 17.4 | Parse without owned strings per header (parent of 17.4.1 to 17.4.5) | 2 | in progress | [#594](https://github.com/microscaler/BRRTRouter/issues/594) |
| 17.4.1 | Parse pin tests, `SharedStr` and the migration surface | 2 | done: no count moved | [#608](https://github.com/microscaler/BRRTRouter/issues/608) |
| 17.4.2 | Shared values in `HeaderVec` and `ParamVec` (the one breaking change) | 2 | in review: 103 to 74 | [#609](https://github.com/microscaler/BRRTRouter/issues/609) |
| 17.4.3 | The rest of parse in the head buffer (header values went with 17.4.2) | 2 | todo | [#610](https://github.com/microscaler/BRRTRouter/issues/610) |
| 17.4.4 | The remaining response header values shared (CORS lists went with 17.4.2) | 2 | todo | [#611](https://github.com/microscaler/BRRTRouter/issues/611) |
| 17.4.5 | The after hooks share the request head | 2 | todo | [#612](https://github.com/microscaler/BRRTRouter/issues/612) |
| 17.5 | Dispatch: reuse the reply channel and the handler wrapper | 2 | todo | [#595](https://github.com/microscaler/BRRTRouter/issues/595) |
| 17.6 | Trace context, redaction, request id and Server-Timing on the stack | 2 | todo | [#596](https://github.com/microscaler/BRRTRouter/issues/596) |
| 17.7 | Typed response straight to bytes when it is not being checked | 3 | todo | [#597](https://github.com/microscaler/BRRTRouter/issues/597) |
| 17.8 | Telemetry: the log event and the span | 3 | todo | [#598](https://github.com/microscaler/BRRTRouter/issues/598) |
| 17.9 | Enforcement: lints, cargo rules and the path to zero | 4 | todo | [#599](https://github.com/microscaler/BRRTRouter/issues/599) |
