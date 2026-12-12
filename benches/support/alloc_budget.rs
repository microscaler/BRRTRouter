//! The allocation budget (`benches/alloc_budget.toml`) and the by-stage grouping of sampled
//! allocation sites. Shared by `benches/request_path.rs` (which measures) and
//! `tests/alloc_budget_tests.rs` (which tests the rules without measuring).
//!
//! Nothing here allocates on the measured path: all of it runs before or after a measurement.

use std::collections::BTreeMap;

/// The telemetry configurations the budget covers, in the order they are reported.
///
/// | name | bench environment |
/// |---|---|
/// | `off` | `BRRTR_BENCH_LOG=off` |
/// | `otlp` | `BRRTR_BENCH_OTEL=prod` |
/// | `json_log` | none (the default JSON log layer) |
pub const CONFIGS: [&str; 3] = ["off", "otlp", "json_log"];

/// Operating systems (`std::env::consts::OS`) that may carry override tables in the budget file.
pub const OVERRIDE_OS: [&str; 3] = ["macos", "windows", "freebsd"];

/// How far below its budget a count may be before the budget has to be lowered (the ratchet).
pub const RATCHET_SLACK: u64 = 2;

/// Allocations per request allowed for every scenario of every telemetry configuration.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Budget {
    /// configuration -> scenario -> allocations per request.
    pub configs: BTreeMap<String, BTreeMap<String, u64>>,
}

impl Budget {
    /// Parses the budget file for this operating system (see [`Budget::parse_for`]).
    ///
    /// # Errors
    ///
    /// As [`Budget::parse_for`].
    pub fn parse(text: &str) -> Result<Self, String> {
        Self::parse_for(text, std::env::consts::OS)
    }

    /// Parses the budget file: one table per configuration, one `scenario = count` per line.
    ///
    /// The top-level tables are the reference counts (Linux, what CI measures). A table named
    /// after another operating system (`[macos.otlp]`, names as `std::env::consts::OS`) replaces
    /// single rows of a configuration there, for counts that differ because a dependency
    /// allocates differently on that platform.
    ///
    /// # Errors
    ///
    /// A message naming the offending table or key when the text is not TOML, a table is not
    /// one of [`CONFIGS`] or an operating system's overrides, a configuration is missing, an
    /// override names a scenario the configuration does not have, or a count is not a
    /// non-negative integer.
    pub fn parse_for(text: &str, os: &str) -> Result<Self, String> {
        let table: toml::Table = text.parse().map_err(|e| format!("not TOML: {e}"))?;
        let mut configs = BTreeMap::new();
        let mut overrides: Vec<(&String, &toml::Table)> = Vec::new();
        for (config, value) in &table {
            if OVERRIDE_OS.contains(&config.as_str()) {
                let Some(per_config) = value.as_table() else {
                    return Err(format!("[{config}] is not a table"));
                };
                if config == os {
                    for (name, rows) in per_config {
                        let Some(rows) = rows.as_table() else {
                            return Err(format!("[{config}.{name}] is not a table"));
                        };
                        overrides.push((name, rows));
                    }
                }
                continue;
            }
            if !CONFIGS.contains(&config.as_str()) {
                return Err(format!(
                    "unknown configuration [{config}] (expected one of {CONFIGS:?})"
                ));
            }
            let Some(rows) = value.as_table() else {
                return Err(format!("[{config}] is not a table"));
            };
            let mut scenarios = BTreeMap::new();
            for (scenario, count) in rows {
                let count = count
                    .as_integer()
                    .and_then(|c| u64::try_from(c).ok())
                    .ok_or_else(|| {
                        format!("[{config}] {scenario}: expected a non-negative integer")
                    })?;
                scenarios.insert(scenario.clone(), count);
            }
            configs.insert(config.clone(), scenarios);
        }
        for config in CONFIGS {
            if !configs.contains_key(config) {
                return Err(format!("missing configuration [{config}]"));
            }
        }
        for (config, rows) in overrides {
            let Some(base) = configs.get_mut(config) else {
                return Err(format!("[{os}.{config}]: unknown configuration"));
            };
            for (scenario, count) in rows {
                let count = count
                    .as_integer()
                    .and_then(|c| u64::try_from(c).ok())
                    .ok_or_else(|| {
                        format!("[{os}.{config}] {scenario}: expected a non-negative integer")
                    })?;
                match base.get_mut(scenario) {
                    Some(row) => *row = count,
                    None => {
                        return Err(format!(
                        "[{os}.{config}] {scenario}: overrides a scenario [{config}] does not have"
                    ))
                    }
                }
            }
        }
        Ok(Self { configs })
    }
}

/// One scenario's measured allocations per request (the median of the rounds).
#[derive(Debug, Clone, PartialEq)]
pub struct Measured {
    /// Scenario name, as `benches/request_path.rs` prints it.
    pub scenario: String,
    /// Allocations per request.
    pub allocs: f64,
}

/// The whole count a measurement is compared by: amortised fractions (a buffer that grows once
/// in many requests) round to the nearest allocation.
#[must_use]
pub fn whole(allocs: f64) -> u64 {
    if allocs.is_finite() && allocs > 0.0 {
        allocs.round() as u64
    } else {
        0
    }
}

/// Checks one configuration's measurements against its budget.
///
/// Returns one message per failure, each naming the configuration, the scenario and both
/// counts; empty when the budget holds. It fails when:
///
/// - a count is above its budget;
/// - a count is more than [`RATCHET_SLACK`] below its budget (lower the budget in the same PR);
/// - the budget names a scenario that was not measured, or a measured scenario has no budget.
#[must_use]
pub fn check(budget: &Budget, config: &str, measured: &[Measured]) -> Vec<String> {
    let mut failures = Vec::new();
    let Some(rows) = budget.configs.get(config) else {
        failures.push(format!(
            "[{config}]: no budget table for this configuration"
        ));
        return failures;
    };
    for m in measured {
        let got = whole(m.allocs);
        match rows.get(&m.scenario) {
            None => failures.push(format!(
                "[{config}] {}: measured {got} allocations per request but the scenario has no \
                 budget; add `{} = {got}` to benches/alloc_budget.toml",
                m.scenario, m.scenario
            )),
            Some(&allowed) if got > allowed => failures.push(format!(
                "[{config}] {}: {got} allocations per request, budget {allowed} (+{}); remove \
                 the new allocations (BRRTR_BENCH_SITES=1 with --by-stage shows where they are)",
                m.scenario,
                got - allowed
            )),
            Some(&allowed) if got + RATCHET_SLACK < allowed => failures.push(format!(
                "[{config}] {}: {got} allocations per request, budget {allowed} (-{}); the \
                 count fell: lower the budget to {got} in benches/alloc_budget.toml in this PR",
                m.scenario,
                allowed - got
            )),
            Some(_) => {}
        }
    }
    for scenario in rows.keys() {
        if !measured.iter().any(|m| &m.scenario == scenario) {
            failures.push(format!(
                "[{config}] {scenario}: in benches/alloc_budget.toml but not a scenario of \
                 benches/request_path.rs"
            ));
        }
    }
    failures
}

/// The part of the request path an allocation belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Stage {
    /// Request line, headers, cookies, query and body into the request the service works on.
    Parse,
    /// Route match and path parameters.
    Route,
    /// Security providers (API key, JWT) and their caches.
    Security,
    /// Request and response schema validation.
    Validation,
    /// Hand-off to the handler coroutine and back (channels, parking, the reply).
    Dispatch,
    /// The typed handler: request conversion, the controller, the response value.
    Handler,
    /// Middleware hooks (CORS, metrics) and what dispatch copies for them.
    Middleware,
    /// Spans, log events, trace context, header redaction, request ids.
    Telemetry,
    /// Response headers and body onto the wire.
    Write,
    /// Inlined into `AppService::serve` with no finer frame left in a release build.
    Service,
    /// The coroutine runtime and anything else outside the request path.
    Other,
}

impl Stage {
    /// Every stage, in request order.
    pub const ALL: [Stage; 11] = [
        Stage::Parse,
        Stage::Route,
        Stage::Security,
        Stage::Validation,
        Stage::Dispatch,
        Stage::Handler,
        Stage::Middleware,
        Stage::Telemetry,
        Stage::Write,
        Stage::Service,
        Stage::Other,
    ];

    /// Name used in the by-stage table.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Stage::Parse => "parse",
            Stage::Route => "route",
            Stage::Security => "security",
            Stage::Validation => "validation",
            Stage::Dispatch => "dispatch",
            Stage::Handler => "handler",
            Stage::Middleware => "middleware",
            Stage::Telemetry => "telemetry",
            Stage::Write => "write",
            Stage::Service => "service (unattributed)",
            Stage::Other => "other",
        }
    }
}

/// Frame-name fragments and the stage they mean. A frame is classified by the first fragment it
/// contains, so the order is part of the rule: the narrow fragments come first.
const RULES: &[(&str, Stage)] = &[
    // Telemetry reached from any stage is telemetry.
    ("tracing_subscriber::", Stage::Telemetry),
    ("tracing_opentelemetry::", Stage::Telemetry),
    ("tracing_core::", Stage::Telemetry),
    ("tracing::", Stage::Telemetry),
    ("opentelemetry", Stage::Telemetry),
    ("microscaler_observability::", Stage::Telemetry),
    ("may_tracing::", Stage::Telemetry),
    ("brrtrouter::otel::", Stage::Telemetry),
    ("brrtrouter::server::access_log::", Stage::Telemetry),
    ("brrtrouter::sanitize::", Stage::Telemetry),
    ("brrtrouter::ids::", Stage::Telemetry),
    ("brrtrouter::stack_probe::", Stage::Telemetry),
    ("brrtrouter::server::http_metrics::", Stage::Telemetry),
    ("brrtrouter::server::queue_metrics::", Stage::Telemetry),
    ("brrtrouter::server::observability::", Stage::Telemetry),
    ("::RequestLogger>::", Stage::Telemetry),
    // The copy of the request head exists only for the `after` hooks.
    ("HandlerRequest>::without_payload", Stage::Middleware),
    ("brrtrouter::middleware::", Stage::Middleware),
    ("brrtrouter::security::", Stage::Security),
    ("::security::SecurityProvider>::", Stage::Security),
    ("jsonwebtoken::", Stage::Security),
    ("brrtrouter::server::security_setup::", Stage::Security),
    ("brrtrouter::validator", Stage::Validation),
    ("brrtrouter::server::param_validation::", Stage::Validation),
    (
        "brrtrouter::server::response_validation::",
        Stage::Validation,
    ),
    ("jsonschema::", Stage::Validation),
    ("brrtrouter::router::", Stage::Route),
    // Path and query values converted for the typed request.
    (
        "brrtrouter::server::request::decode_param_value",
        Stage::Handler,
    ),
    ("brrtrouter::server::request::", Stage::Parse),
    ("may_minihttp::request::", Stage::Parse),
    ("httparse::", Stage::Parse),
    ("brrtrouter::server::response::", Stage::Write),
    ("brrtrouter::server::server_timing::", Stage::Write),
    ("RouteMeta>::content_type_for", Stage::Write),
    ("may_minihttp::response::", Stage::Write),
    ("brrtrouter::typed::", Stage::Handler),
    ("pet_store::", Stage::Handler),
    ("brrtrouter::http::", Stage::Handler),
    ("may::sync::", Stage::Dispatch),
    ("Dispatcher>::", Stage::Dispatch),
    ("brrtrouter::dispatcher::core::dispatch", Stage::Dispatch),
    ("AppService>::serve", Stage::Service),
    ("AppService as may_minihttp", Stage::Service),
];

/// Frames that say nothing about the stage: the values every stage passes around, and the
/// coroutine entry frames whose generic arguments name every type of the closure they start.
fn neutral(frame: &str) -> bool {
    frame.contains("HandlerResponse>::")
        || (frame.contains("HandlerRequest>::") && !frame.contains("without_payload"))
        || frame.contains("generator::")
        || frame.contains("may::coroutine")
}

/// The stage of one sampled allocation, from its backtrace's function names, innermost first.
///
/// The innermost frame that matches a rule decides, so an allocation made by the JSON log layer
/// inside dispatch is telemetry and a header set by the CORS hook is middleware.
pub fn stage_of<'a>(frames: impl IntoIterator<Item = &'a str>) -> Stage {
    for frame in frames {
        if neutral(frame) {
            // Where the handler's loop was inlined into its coroutine's entry frame (macOS
            // builds), that frame is all that is left of the typed handler.
            if frame.starts_with("<generator::stack::StackBox<")
                && frame.contains("brrtrouter::typed::core::spawn_typed")
            {
                return Stage::Handler;
            }
            continue;
        }
        if let Some((_, stage)) = RULES.iter().find(|(needle, _)| frame.contains(needle)) {
            return *stage;
        }
    }
    Stage::Other
}

/// Checks that two by-stage tables (percent of the samples per stage) agree within `tolerance`
/// points on every stage.
///
/// # Errors
///
/// One line per stage that differs by more than the tolerance.
pub fn shares_agree(
    a: &BTreeMap<Stage, f64>,
    b: &BTreeMap<Stage, f64>,
    tolerance: f64,
) -> Result<(), String> {
    let mut wrong = Vec::new();
    for stage in Stage::ALL {
        let (x, y) = (
            a.get(&stage).copied().unwrap_or(0.0),
            b.get(&stage).copied().unwrap_or(0.0),
        );
        if (x - y).abs() > tolerance {
            wrong.push(format!(
                "{}: {x:.1}% against {y:.1}% (more than {tolerance} points apart)",
                stage.name()
            ));
        }
    }
    if wrong.is_empty() {
        Ok(())
    } else {
        Err(wrong.join("\n"))
    }
}

/// Percent of the samples per stage from per-stage sample counts.
#[must_use]
pub fn shares(counts: &BTreeMap<Stage, u64>) -> BTreeMap<Stage, f64> {
    let total: u64 = counts.values().sum();
    counts
        .iter()
        .map(|(s, c)| {
            (
                *s,
                if total == 0 {
                    0.0
                } else {
                    100.0 * *c as f64 / total as f64
                },
            )
        })
        .collect()
}
