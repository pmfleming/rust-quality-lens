use super::{Config, Pair, analyze};
use anyhow::Result;
use serde_json::Value;

fn pair() -> Pair {
    Pair {
        id: "scopes".into(),
        path: "src/lib.rs".into(),
        receiver: "s".into(),
        enter: "enter".into(),
        leave: "leave".into(),
        baseline_manual_sites: Some(1),
    }
}
fn report(body: &str) -> Result<Value> {
    analyze(&pair(), &format!("fn f(s: &mut Scopes) {{ {body} }}"))
}
fn potential(row: &Value) -> usize {
    row["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| f["rule_id"] == "rust.balance.potential-imbalance")
        .count()
}

#[test]
fn nesting_branching_and_early_error_paths_are_not_call_count_comparisons() -> Result<()> {
    for body in [
        "s.enter(); s.leave();",
        "s.enter(); s.enter(); s.leave(); s.leave();",
        "s.enter(); if flag { s.leave(); return; } else { s.leave(); }",
        "s.enter(); match flag { true => s.leave(), false => s.leave() }",
        "if flag { s.enter(); s.leave(); }",
    ] {
        let row = report(body)?;
        assert_eq!(
            row["functions"][0]["status"], "balanced-supported-paths",
            "{body}: {row}"
        );
        assert_eq!(potential(&row), 0);
    }
    for body in [
        "s.enter(); if flag { return; } s.leave();",
        "s.enter(); fallible()?; s.leave();",
        "s.enter(); if flag { s.leave(); }",
        "if flag { s.enter(); } else { s.leave(); }",
        "s.leave(); s.enter();",
        "s.enter(); s.enter(); s.leave();",
        "s.enter(); return fallible()?;",
        "s.enter(); let Some(x) = value else { return; }; s.leave();",
        "s.enter(); flag && { s.leave(); true };",
    ] {
        let row = report(body)?;
        assert!(potential(&row) > 0, "{body}: {row}");
        assert_eq!(row["status"], "evaluated", "{body}: {row}");
    }
    Ok(())
}

#[test]
fn unknown_paths_do_not_manufacture_balanced_or_leaking_continuations() -> Result<()> {
    for body in [
        "s.enter(); for _ in values { s.leave(); }",
        "s.enter(); loop { s.leave(); break; }",
        "s.enter(); while flag { s.leave(); continue; }",
        "s.enter(); finish!(s);",
        "s.enter(); helper(s);",
        "s.enter(); let alias = &mut s; alias.leave();",
        "s.enter(); let f = || s.leave(); f();",
        "s.enter(); wait().await; s.leave();",
        "s.enter(); s.other(); s.leave();",
        "s.enter(); s = replacement; s.leave();",
        "s.enter(); let s = replacement; s.leave();",
        "s.enter(); let s; s.leave();",
        "s.enter(); Scopes::leave(s);",
        "s.enter(); let (s, _) = replacement; s.leave();",
        "s.enter(); match flag { x if condition => s.leave(), _ => s.leave() }",
        "s.enter(); #[cfg(feature = \"maybe\")] s.leave();",
    ] {
        let row = report(body)?;
        assert_eq!(row["functions"][0]["status"], "unknown", "{body}: {row}");
        assert_eq!(
            potential(&row),
            0,
            "unknown effects must not invent a continuation: {body}: {row}"
        );
    }
    let row = report("s.enter(); if flag { return; } helper(s); s.leave();")?;
    assert_eq!(row["status"], "unknown");
    assert!(
        potential(&row) > 0,
        "retain supported positive evidence alongside unknown paths"
    );
    Ok(())
}

#[test]
fn sites_are_receiver_specific_and_function_local_with_baseline_warnings() -> Result<()> {
    let row = analyze(
        &pair(),
        "fn a(s: &mut S) { s.enter(); } fn b(s: &mut S) { s.leave(); } fn c() { other.enter(); other.leave(); }",
    )?;
    assert_eq!(row["observed_manual_sites"], 1);
    assert_eq!(potential(&row), 2);
    let row = report("s.enter(); s.leave(); fn nested(s: &mut S) { s.enter(); s.leave(); }")?;
    assert_eq!(row["observed_manual_sites"], 2);
    assert_eq!(row["functions"].as_array().map(Vec::len), Some(2));
    assert_eq!(row["manual_sites_increase"], 1);
    assert_eq!(
        row["findings"][0]["rule_id"],
        "rust.balance.manual-sites-increase"
    );
    assert_eq!(potential(&row), 0);
    let row = report("return; s.enter();")?;
    assert_eq!(
        row["observed_manual_sites"], 1,
        "authored sites include unreachable code"
    );
    assert_eq!(
        potential(&row),
        0,
        "unreachable entry is not a potential leaking path"
    );
    Ok(())
}

#[test]
fn unsupported_scope_and_missing_matches_abstain() -> Result<()> {
    for source in [
        "#[cfg(test)] fn f(s: &mut S) { s.enter(); s.leave(); }",
        "#[transform] fn f(s: &mut S) { s.enter(); s.leave(); }",
        "fn f(s: &mut S) { s.enter(); s.leave(); } fn g() { hidden!(); }",
        "#[cfg(test)] fn f() { fn nested(s: &mut S) { s.enter(); s.leave(); } }",
        "#[cfg(test)] mod inner { fn f(s: &mut S) { s.enter(); s.leave(); } }",
        "async fn f(s: &mut S) { s.enter(); s.leave(); }",
        "fn f(s: &mut S) { s.enter(); s.leave(); } generate!();",
        "fn f() {}",
    ] {
        assert_eq!(analyze(&pair(), source)?["status"], "unknown", "{source}");
    }
    assert!(analyze(&pair(), "fn incomplete(").is_err());
    assert!(
        Config {
            pairs: vec![pair(), pair()]
        }
        .validate()
        .is_err()
    );
    let mut bad = pair();
    bad.receiver = "get_scopes()".into();
    assert!(Config { pairs: vec![bad] }.validate().is_err());
    for path in [
        "src/./lib.rs",
        "src//lib.rs",
        "src/../lib.rs",
        "/src/lib.rs",
    ] {
        let mut bad = pair();
        bad.path = path.into();
        assert!(Config { pairs: vec![bad] }.validate().is_err(), "{path}");
    }
    Ok(())
}

#[test]
fn analysis_budgets_abstain_instead_of_claiming_a_clean_result() -> Result<()> {
    for body in [
        (0..9).map(|_| "if flag { s.enter(); }").collect::<String>(),
        "s.enter();".repeat(129),
        format!("{}s.enter(){};", "(".repeat(140), ")".repeat(140)),
    ] {
        let row = report(&body)?;
        assert_eq!(row["status"], "unknown");
        assert!(
            row["functions"][0]["unknown_reasons"]
                .to_string()
                .contains("budget")
        );
    }
    let configs = Config {
        pairs: (0..65)
            .map(|i| {
                let mut p = pair();
                p.id = format!("pair-{i}");
                p.receiver = format!("s{i}");
                p
            })
            .collect(),
    };
    assert!(configs.validate().is_err());
    Ok(())
}
