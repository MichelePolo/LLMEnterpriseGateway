//! The cases of the reference (`spec/fixtures/capability-tests/0.1/cases.json`), replayed
//! on this crate: the same outcome and code for every case, the same estimate and
//! confirmation, the same answer of the cap. `spec/tools/capability_tests.py` checks the
//! same file, so the two implementations cannot drift apart.

use lgw_canonical::{ClientContext, Dialect, Warning};
use lgw_capability_tests::{
    Code, Color, Observation, Outcome, ProbeName, Seen, Suite, UnitPrice, Verdict, allowed,
    api_key_id, ceiling, confirmation, estimate, evaluate_one, valid_test_id, worst,
};
use lgw_config::money;
use serde_json::{Value, json};

fn load(path: &str) -> Value {
    let text = std::fs::read_to_string(format!("{}/../../{path}", env!("CARGO_MANIFEST_DIR")))
        .unwrap_or_else(|e| panic!("{path}: {e}"));
    serde_json::from_str(&text).unwrap()
}

fn cases() -> Value {
    load("spec/fixtures/capability-tests/0.1/cases.json")
}

fn from<T: serde::de::DeserializeOwned>(v: &Value) -> T {
    serde_json::from_value(v.clone()).unwrap_or_else(|e| panic!("{e}: {v}"))
}

fn observation(v: &Value) -> Observation {
    let seen = if let Some(r) = v.get("response") {
        Some(Seen::Response(Box::new(from(r))))
    } else if let Some(s) = v.get("stream") {
        Some(Seen::Stream(from(s)))
    } else {
        v.get("error").map(|e| Seen::Error(from(e)))
    };
    Observation {
        node: v.get("node").map(from),
        request_warnings: v
            .get("request_warnings")
            .map(from::<Vec<Warning>>)
            .unwrap_or_default(),
        seen,
    }
}

fn price(v: &Value) -> Option<UnitPrice> {
    let p = v.get("price")?;
    let s = |k: &str| p.get(k).and_then(Value::as_str);
    Some(UnitPrice::parse(s("input_per_mtok"), s("output_per_mtok"), s("per_request")).unwrap())
}

#[test]
fn every_case_has_the_outcome_of_the_reference() {
    let suite = Suite::get();
    let cases = cases();
    assert_eq!(cases["suite_version"], suite.suite_version.as_str());
    let all = cases["cases"].as_array().unwrap();
    assert!(all.len() >= 74, "{} cases", all.len());
    for case in all {
        let name = case["name"].as_str().unwrap();
        let probe = suite.probe(from(&case["probe"]));
        let colors: Vec<Color> = case.get("colors").map(from).unwrap_or_default();
        let verdicts: Vec<Verdict> = case["observations"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
            .map(|(i, o)| evaluate_one(probe, &observation(o), probe.color(i, &colors)))
            .collect();
        let want: Verdict = (from(&case["outcome"]), from(&case["code"]));
        assert_eq!(worst(&verdicts), Some(want), "«{name}»");
    }
}

#[test]
fn estimates_and_confirmations_match_the_reference() {
    for e in cases()["estimates"].as_array().unwrap() {
        let name = e["name"].as_str().unwrap();
        let probes: Vec<ProbeName> = from(&e["probes"]);
        let amount = estimate(&probes, price(e).as_ref());
        assert_eq!(
            amount.map(money::format).as_deref(),
            e.get("amount").and_then(Value::as_str),
            "«{name}»"
        );
        let local = e["local"].as_bool().unwrap();
        assert_eq!(
            confirmation(local, amount),
            from(&e["confirmation"]),
            "«{name}»"
        );
    }
}

#[test]
fn the_cap_matches_the_reference() {
    let suite = Suite::get();
    for c in cases()["caps"].as_array().unwrap() {
        let name = c["name"].as_str().unwrap();
        let probe = suite.probe(from(&c["probe"]));
        let index = c["request"].as_u64().unwrap() as usize;
        let amount = |k: &str| money::parse(c[k].as_str().unwrap()).unwrap();
        let got = allowed(
            probe,
            index,
            price(c).as_ref(),
            amount("spent"),
            amount("max_cost"),
        );
        assert_eq!(got, c["allowed"].as_bool().unwrap(), "«{name}»");
    }
}

#[test]
fn the_ceiling_of_a_request_is_what_the_cap_counts() {
    let probe = Suite::get().probe(ProbeName::Tools);
    let price = UnitPrice::parse(Some("3"), Some("15"), None).unwrap();
    // 300 × 3 + 1024 × 15 per million: the vector «exactly at the cap».
    assert_eq!(money::format(ceiling(probe, 0, &price)), "0.01626");
    let odd = UnitPrice::parse(Some("0.0000000001"), None, None).unwrap();
    assert_eq!(ceiling(probe, 0, &odd), 1, "rounded up, never down to zero");
    assert_eq!(ceiling(probe, 9, &price), 0);
}

#[test]
fn without_a_price_the_cap_fails_closed() {
    let probe = Suite::get().probe(ProbeName::Tools);
    assert!(!allowed(probe, 0, None, 0, money::parse("100").unwrap()));
    assert!(!allowed(probe, 9, Some(&UnitPrice::default()), 0, 1));
}

#[test]
fn every_request_of_the_suite_is_a_canonical_request() {
    let suite = Suite::get();
    assert_eq!(suite.version(), "0.1");
    let colors = [Color::Yellow, Color::Green];
    for name in ProbeName::ALL {
        let probe = suite.probe(name);
        assert_eq!(probe.name.as_str(), probe.capability);
        for index in 0..probe.requests.len() {
            let client = ClientContext {
                dialect: Dialect::ChatCompletions,
                api_key_id: api_key_id("ctest_0123456789abcdef"),
                tenant: None,
                user_agent: None,
                session_hint: None,
                forwardable_headers: None,
                metadata: None,
                constraints: None,
                unknown_fields: None,
            };
            let req = probe
                .request(index, &colors, format!("req_{index}"), "m".into(), client)
                .unwrap_or_else(|e| panic!("{}[{index}]: {e}", name.as_str()));
            assert_eq!(req.model, "m");
            let text = serde_json::to_string(&req).unwrap();
            assert!(!text.contains("<color>"), "{}[{index}]", name.as_str());
            if let Some(color) = probe.color(index, &colors) {
                assert!(text.contains(&suite.colors[&color].png_base64));
            }
        }
    }
    let vision = suite.probe(ProbeName::Vision);
    assert_eq!(vision.color(0, &colors), Some(Color::Yellow));
    assert_eq!(vision.color(1, &colors), Some(Color::Green));
}

#[test]
fn codes_and_outcomes_agree_with_the_result_schema() {
    let schema = load("spec/schemas/capability-tests/0.1/result.schema.json");
    let validator = jsonschema::validator_for(&schema).unwrap();
    let codes = schema["$defs"]["ProbeResult"]["properties"]["code"]["enum"]
        .as_array()
        .unwrap();
    assert_eq!(codes.len(), 28);
    for c in codes {
        let code: Code = from(c);
        for outcome in [Outcome::Passed, Outcome::Failed, Outcome::Inconclusive] {
            let record = json!({"name": "tools", "outcome": outcome, "code": code,
                                "requests": 1, "duration_ms": 0});
            assert_eq!(
                validator.is_valid(&record),
                outcome == code.outcome(),
                "{c} with {outcome:?}"
            );
        }
    }
}

#[test]
fn node_conditions_are_the_codes_the_cases_give_to_the_node() {
    let mut given: Vec<Code> = cases()["cases"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|c| c["observations"].as_array().cloned().unwrap_or_default())
        .filter_map(|o| o.get("node").map(from::<Code>))
        .collect();
    given.sort_by_key(|c| format!("{c:?}"));
    given.dedup();
    let schema: Value = serde_json::from_str(lgw_capability_tests::RESULT_SCHEMA_JSON).unwrap();
    let mut conditions: Vec<Code> = schema["$defs"]["ProbeResult"]["properties"]["code"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(from::<Code>)
        .filter(|c| c.node_condition())
        .collect();
    conditions.sort_by_key(|c| format!("{c:?}"));
    assert_eq!(given, conditions);
    assert!(
        conditions
            .iter()
            .all(|c| c.outcome() == Outcome::Inconclusive)
    );
}

#[test]
fn test_ids_and_key_ids() {
    assert!(valid_test_id("ctest_0123456789abcdef"));
    for bad in [
        "ctest_short",
        "ctest_../../etc",
        "ptest_0123456789",
        "ctest_",
    ] {
        assert!(!valid_test_id(bad), "{bad}");
    }
    assert_eq!(api_key_id("ctest_0123456789abcdef"), "cpt_0123456789abcdef");
}
