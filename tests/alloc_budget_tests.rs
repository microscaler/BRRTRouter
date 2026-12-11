//! Story 17.1: the rules of the allocation budget gate, tested without measuring.
//!
//! `cargo bench --bench request_path -- --check` measures every non-BFF scenario under the three
//! telemetry configurations and applies `alloc_budget::check` to `benches/alloc_budget.toml`
//! (run by hand until the `alloc-budget` CI job exists). Measuring needs the bench profile and a process per configuration,
//! so it is not repeated here; these tests pin what the gate does with a measurement:
//!
//! - positive: a budget equal to the count passes; the scenario with a body is budgeted in
//!   every configuration; sampled by-stage shares that agree pass; frames map to stages;
//! - negative: a budget below the count fails and names the scenario and both counts; a budget
//!   left above the count fails with the ratchet message; a scenario the bench does not have
//!   fails; a malformed budget file is refused.
//!
//! `--check-sampler` runs P3 for real: `BRRTR_BENCH_SITES=37` against `=1`.

#[path = "../benches/support/alloc_budget.rs"]
#[allow(dead_code)]
mod alloc_budget;

use alloc_budget::{check, shares, shares_agree, stage_of, whole, Budget, Measured, Stage};
use std::collections::BTreeMap;

/// The scenarios `benches/request_path.rs` budgets (its non-BFF scenarios).
const SCENARIOS: [&str; 5] = [
    "get_pet",
    "list_pets_query",
    "get_post_2_params",
    "add_pet_json_body",
    "secure_jwt",
];

/// The reference (Linux) budget, whatever platform the tests run on.
fn committed_budget() -> Budget {
    let text = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/benches/alloc_budget.toml"
    ))
    .expect("benches/alloc_budget.toml");
    Budget::parse_for(&text, "linux").expect("benches/alloc_budget.toml parses")
}

#[test]
fn alloc_budget_positive_os_table_overrides_single_rows_on_that_os_only() {
    let text = "[off]\nget_pet = 129\n[otlp]\nget_pet = 181\nsecure_jwt = 200\n[json_log]\n\
                [macos.otlp]\nget_pet = 182\n";
    let linux = Budget::parse_for(text, "linux").expect("linux");
    let macos = Budget::parse_for(text, "macos").expect("macos");
    assert_eq!(linux.configs["otlp"]["get_pet"], 181);
    assert_eq!(macos.configs["otlp"]["get_pet"], 182);
    assert_eq!(macos.configs["otlp"]["secure_jwt"], 200);
    assert_eq!(macos.configs["off"], linux.configs["off"]);
    // The committed file parses for every platform it names.
    let committed = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/benches/alloc_budget.toml"
    ))
    .expect("budget");
    for os in ["linux", "macos", "windows"] {
        Budget::parse_for(&committed, os).expect(os);
    }
}

#[test]
fn alloc_budget_negative_os_override_of_unknown_scenario_or_config_is_refused() {
    let base = "[off]\nget_pet = 129\n[otlp]\n[json_log]\n";
    for (extra, why) in [
        ("[macos.off]\nget_unicorn = 1\n", "does not have"),
        ("[macos.debug_log]\nget_pet = 1\n", "unknown configuration"),
        ("[macos.off]\nget_pet = -1\n", "non-negative integer"),
        ("[macos]\noff = 3\n", "is not a table"),
    ] {
        let text = format!("{base}{extra}");
        let err = Budget::parse_for(&text, "macos").expect_err(extra);
        assert!(err.contains(why), "{extra:?}: {err}");
    }
    // Another platform's overrides are not applied, but a malformed table is still refused.
    assert!(Budget::parse_for(&format!("{base}[macos.off]\nget_unicorn = 1\n"), "linux").is_ok());
    assert!(Budget::parse_for(&format!("macos = 3\n{base}"), "linux").is_err());
}

/// Measurements that sit exactly on the committed budget of `config`.
fn on_budget(budget: &Budget, config: &str) -> Vec<Measured> {
    budget.configs[config]
        .iter()
        .map(|(scenario, count)| Measured {
            scenario: scenario.clone(),
            allocs: *count as f64,
        })
        .collect()
}

fn with_row(config: &str, scenario: &str, delta: i64) -> Budget {
    let mut budget = committed_budget();
    let row = budget
        .configs
        .get_mut(config)
        .and_then(|rows| rows.get_mut(scenario))
        .expect("row");
    *row = row.checked_add_signed(delta).expect("count");
    budget
}

#[test]
fn alloc_budget_positive_p1_budget_equal_to_measured_passes() {
    let budget = committed_budget();
    for config in alloc_budget::CONFIGS {
        let failures = check(&budget, config, &on_budget(&budget, config));
        assert!(failures.is_empty(), "{failures:?}");
    }
}

#[test]
fn alloc_budget_positive_p1_amortised_fraction_and_two_below_pass() {
    let budget = Budget::parse("[off]\nget_pet = 129\n[otlp]\n[json_log]\n").expect("budget");
    for allocs in [129.24, 128.6, 127.0, 126.51] {
        let got = [Measured {
            scenario: "get_pet".into(),
            allocs,
        }];
        assert!(check(&budget, "off", &got).is_empty(), "{allocs}");
    }
    assert_eq!(whole(129.24), 129);
    assert_eq!(whole(129.5), 130);
    assert_eq!(whole(f64::NAN), 0);
    assert_eq!(whole(-1.0), 0);
}

#[test]
fn alloc_budget_positive_p2_body_scenario_is_counted_and_budgeted() {
    let budget = committed_budget();
    for config in alloc_budget::CONFIGS {
        let rows = &budget.configs[config];
        assert!(
            rows.get("add_pet_json_body").is_some_and(|c| *c > 0),
            "[{config}] add_pet_json_body has no budget"
        );
        let names: Vec<&str> = rows.keys().map(String::as_str).collect();
        let mut expected = SCENARIOS.to_vec();
        expected.sort_unstable();
        assert_eq!(names, expected, "[{config}] budgets every non-BFF scenario");
    }
}

#[test]
fn alloc_budget_positive_telemetry_only_adds() {
    let budget = committed_budget();
    for scenario in SCENARIOS {
        let off = budget.configs["off"][scenario];
        assert!(budget.configs["otlp"][scenario] > off, "{scenario}: otlp");
        assert!(
            budget.configs["json_log"][scenario] > off,
            "{scenario}: json_log"
        );
    }
}

#[test]
fn alloc_budget_positive_p3_shares_within_two_points_agree() {
    let a: BTreeMap<Stage, u64> = [
        (Stage::Parse, 210),
        (Stage::Middleware, 350),
        (Stage::Service, 440),
    ]
    .into();
    let b: BTreeMap<Stage, u64> = [
        (Stage::Parse, 22),
        (Stage::Middleware, 34),
        (Stage::Service, 43),
        (Stage::Other, 1),
    ]
    .into();
    assert!(shares_agree(&shares(&a), &shares(&b), 2.0).is_ok());
    let total: f64 = shares(&a).values().sum();
    assert!((total - 100.0).abs() < 1e-9);
    assert!(shares(&BTreeMap::new()).is_empty());
}

#[test]
fn alloc_budget_positive_stage_of_innermost_matching_frame_decides() {
    let serve = "<brrtrouter::server::service::AppService>::serve";
    let dispatch = "<brrtrouter::dispatcher::core::Dispatcher>::dispatch_with_id";
    let cors_after = "<brrtrouter::middleware::cors::CorsMiddleware as brrtrouter::middleware::core::Middleware>::after";
    let cases: [(&[&str], Stage); 12] = [
        (&["brrtrouter::server::request::parse_cookies", serve], Stage::Parse),
        (&["<brrtrouter::router::radix::RadixNode>::search", serve], Stage::Route),
        (
            &["<request_path::StaticApiKey as brrtrouter::security::SecurityProvider>::validate", serve],
            Stage::Security,
        ),
        (&["<brrtrouter::validator_cache::ValidatorCache>::get_or_compile", serve], Stage::Validation),
        (
            &["may::sync::mpsc::channel::<alloc::boxed::Box<brrtrouter::dispatcher::core::HandlerResponse>>", dispatch, serve],
            Stage::Dispatch,
        ),
        (
            &["brrtrouter::typed::core::spawn_typed_with_stack_size_and_name::<pet_store::controllers::get_pet::GetPetController>::{closure#0}"],
            Stage::Handler,
        ),
        // A value every stage passes around does not decide: the CORS hook that set the header does.
        (
            &["<brrtrouter::dispatcher::core::HandlerResponse>::set_header", cors_after, dispatch, serve],
            Stage::Middleware,
        ),
        (
            &["<brrtrouter::dispatcher::core::HandlerRequest>::without_payload", dispatch, serve],
            Stage::Middleware,
        ),
        // Telemetry reached from dispatch is telemetry.
        (
            &["<tracing_subscriber::fmt::format::json::Json as tracing_subscriber::fmt::format::FormatEvent<S, N>>::format_event", dispatch, serve],
            Stage::Telemetry,
        ),
        (&["<brrtrouter::sanitize::Sanitizer>::redact_value", serve], Stage::Telemetry),
        (
            &["brrtrouter::server::response::write_handler_response_with_body_policy", serve],
            Stage::Write,
        ),
        (&[serve], Stage::Service),
    ];
    for (frames, stage) in cases {
        assert_eq!(stage_of(frames.iter().copied()), stage, "{frames:?}");
    }
}

#[test]
fn alloc_budget_negative_n1_budget_five_below_measured_fails_and_names_scenario_and_counts() {
    let committed = committed_budget();
    let measured = on_budget(&committed, "off");
    let lowered = with_row("off", "get_pet", -5);
    let failures = check(&lowered, "off", &measured);
    assert_eq!(failures.len(), 1, "{failures:?}");
    let (was, now) = (
        committed.configs["off"]["get_pet"],
        lowered.configs["off"]["get_pet"],
    );
    assert!(failures[0].contains("[off] get_pet"), "{}", failures[0]);
    assert!(
        failures[0].contains(&format!("{was} allocations per request, budget {now} (+5)")),
        "{}",
        failures[0]
    );
}

#[test]
fn alloc_budget_negative_n1_one_above_budget_fails() {
    let budget = Budget::parse("[off]\nget_pet = 129\n[otlp]\n[json_log]\n").expect("budget");
    let got = [Measured {
        scenario: "get_pet".into(),
        allocs: 130.0,
    }];
    assert_eq!(check(&budget, "off", &got).len(), 1);
}

#[test]
fn alloc_budget_negative_n2_budget_five_above_measured_fails_with_ratchet_message() {
    let committed = committed_budget();
    let measured = on_budget(&committed, "json_log");
    let raised = with_row("json_log", "secure_jwt", 5);
    let failures = check(&raised, "json_log", &measured);
    assert_eq!(failures.len(), 1, "{failures:?}");
    let was = committed.configs["json_log"]["secure_jwt"];
    assert!(
        failures[0].contains("[json_log] secure_jwt"),
        "{}",
        failures[0]
    );
    assert!(
        failures[0].contains(&format!("lower the budget to {was}")),
        "{}",
        failures[0]
    );
    // Three below is already outside the slack of two.
    assert_eq!(
        check(
            &with_row("json_log", "secure_jwt", 3),
            "json_log",
            &measured
        )
        .len(),
        1
    );
}

#[test]
fn alloc_budget_negative_n3_unknown_scenario_in_budget_fails() {
    let mut budget = committed_budget();
    let measured = on_budget(&budget, "otlp");
    budget
        .configs
        .get_mut("otlp")
        .expect("otlp")
        .insert("get_unicorn".into(), 7);
    let failures = check(&budget, "otlp", &measured);
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(
        failures[0].contains("[otlp] get_unicorn"),
        "{}",
        failures[0]
    );
    assert!(failures[0].contains("not a scenario"), "{}", failures[0]);
}

#[test]
fn alloc_budget_negative_measured_scenario_without_budget_fails() {
    let mut budget = committed_budget();
    let measured = on_budget(&budget, "off");
    budget
        .configs
        .get_mut("off")
        .expect("off")
        .remove("add_pet_json_body");
    let failures = check(&budget, "off", &measured);
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(failures[0].contains("has no budget"), "{}", failures[0]);
}

#[test]
fn alloc_budget_negative_malformed_budget_file_is_refused() {
    for (text, why) in [
        (
            "[off]\nget_pet = 129\n[otlp]\n",
            "missing configuration [json_log]",
        ),
        (
            "[off]\n[otlp]\n[json_log]\n[debug_log]\nget_pet = 1\n",
            "unknown configuration [debug_log]",
        ),
        (
            "[off]\nget_pet = -3\n[otlp]\n[json_log]\n",
            "non-negative integer",
        ),
        (
            "[off]\nget_pet = \"many\"\n[otlp]\n[json_log]\n",
            "non-negative integer",
        ),
        ("off = 3\notlp = 1\njson_log = 2\n", "is not a table"),
        ("[off\nget_pet = 1\n", "not TOML"),
    ] {
        let err = Budget::parse(text).expect_err(text);
        assert!(err.contains(why), "{text:?}: {err}");
    }
    assert_eq!(
        check(&Budget::default(), "off", &[]),
        vec!["[off]: no budget table for this configuration".to_string()]
    );
}

#[test]
fn alloc_budget_negative_shares_more_than_two_points_apart_disagree() {
    // The defect this story fixes: at a period of 37 only a few positions of each request were
    // sampled, so a stage could read several points off.
    let a: BTreeMap<Stage, f64> = [(Stage::Parse, 16.3), (Stage::Middleware, 27.1)].into();
    let b: BTreeMap<Stage, f64> = [(Stage::Parse, 22.4), (Stage::Middleware, 27.0)].into();
    let err = shares_agree(&a, &b, 2.0).expect_err("apart");
    assert!(err.contains("parse: 16.3% against 22.4%"), "{err}");
    assert!(!err.contains("middleware"), "{err}");
}

#[test]
fn alloc_budget_negative_stage_of_plumbing_and_unknown_frames_are_other() {
    assert_eq!(stage_of([]), Stage::Other);
    assert_eq!(stage_of(["start_thread", "clone3"]), Stage::Other);
    // The coroutine entry frame names every type of the closure it starts; it decides nothing.
    let entry = "<generator::stack::StackBox<<generator::gen_impl::GeneratorImpl<std::io::error::Error, may::coroutine_impl::EventSubscriber>>::init_code<<may::coroutine_impl::Builder>::spawn_impl<<may_minihttp::http_server::HttpServerWithHeaders<brrtrouter::server::service::AppService, 32>>::start<core::net::socket_addr::SocketAddr>::{closure#0}::{closure#0}, ()>::{closure#1}>::{closure#0}>>::call_once";
    assert_eq!(
        stage_of([entry, "generator::detail::gen::gen_init_impl"]),
        Stage::Other
    );
    // The same frame of a typed handler's coroutine is the handler (its loop is inlined there
    // on macOS).
    let handler_entry = "<generator::stack::StackBox<<generator::gen_impl::GeneratorImpl<core::io::error::Error, may::coroutine_impl::EventSubscriber>>::init_code<<may::coroutine_impl::Builder>::spawn_impl<brrtrouter::typed::core::spawn_typed_with_stack_size_and_name<pet_store::controllers::get_pet::GetPetController>::{closure#0}, ()>::{closure#1}>::{closure#0}>>::call_once";
    assert_eq!(stage_of([handler_entry]), Stage::Handler);
}
