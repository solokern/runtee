//! Promises to other programs and to readers: the JSON Schema, the help and the documents.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "tests"
)]

mod common;
use common::Home;
use serde_json::{Value, json};
use std::{fs, path::PathBuf};

fn root(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(path)
}

/// The part of JSON Schema that our schema uses. An unknown keyword is an error, so that no rule
/// is ever skipped without notice.
fn check(schema: &Value, value: &Value, defs: &Value) -> Result<(), String> {
    for (keyword, rule) in schema.as_object().unwrap() {
        let ok = match keyword.as_str() {
            "$schema" | "$id" | "$defs" | "title" | "description" => true,
            "$ref" => {
                let name = rule.as_str().unwrap().strip_prefix("#/$defs/").unwrap();
                check(&defs[name], value, defs)?;
                true
            }
            "const" => value == rule,
            "enum" => rule.as_array().unwrap().contains(value),
            "type" => match rule {
                Value::Array(types) => types.iter().any(|t| has_type(value, t)),
                one => has_type(value, one),
            },
            "minimum" => value.as_f64().is_none_or(|v| v >= rule.as_f64().unwrap()),
            "required" => {
                let names = rule.as_array().unwrap();
                value.is_null()
                    || names
                        .iter()
                        .all(|n| value.get(n.as_str().unwrap()).is_some())
            }
            "properties" => {
                for (name, rule) in rule.as_object().unwrap() {
                    if let Some(value) = value.get(name) {
                        check(rule, value, defs).map_err(|e| format!("{name}: {e}"))?;
                    }
                }
                true
            }
            "items" => {
                for item in value.as_array().into_iter().flatten() {
                    check(rule, item, defs)?;
                }
                true
            }
            "oneOf" => {
                let all = rule.as_array().unwrap().iter();
                all.filter(|s| check(s, value, defs).is_ok()).count() == 1
            }
            other => return Err(format!("the test does not know {other}")),
        };
        if !ok {
            return Err(format!("{keyword} {rule} does not hold for {value}"));
        }
    }
    Ok(())
}

fn has_type(value: &Value, name: &Value) -> bool {
    match name.as_str().unwrap() {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        "integer" => value.is_i64() || value.is_u64(),
        "number" => value.is_number(),
        other => panic!("unknown type {other}"),
    }
}

#[test]
fn the_printed_schema_is_the_published_one() {
    let printed = Home::new().run(&["--schema"]).out;
    let published = fs::read_to_string(root("schemas/v1.output.schema.json")).unwrap();
    assert!(
        printed == published,
        "copy assets/v1.output.schema.json to schemas/"
    );
}

#[test]
fn every_kind_of_output_follows_the_schema() {
    let home = Home::new();
    let schema = home.run(&["--schema"]).json_lines();
    let defs = &schema["$defs"];
    let failing = "echo 'a.c:3:9: error: x'; echo '1 failed, 2 passed in 0.1s'; exit 1";
    let outputs = [
        home.script(&["--json"], failing),
        home.script(&["--json"], "exit 0"),
        home.script(&["--json", "--timeout", "0.1"], "echo; echo hi; sleep 9"),
        home.script(
            &["--json"],
            "echo '--- FAIL: TestA (0.00s)'; echo; echo FAIL; exit 1",
        ),
        home.run(&[
            "inspect",
            "--json",
            home.write("a.log", "x").to_str().unwrap(),
        ]),
        home.run(&["clean", "--json"]),
        home.run(&["config", "--show", "--json"]),
        home.run(&["--json", "--nope"]),
        home.run(&["inspect", "--json", ".env"]),
        home.run(&["inspect", "--json", "missing"]),
    ];
    for ran in outputs {
        let value = ran.json();
        let result = check(&schema, &value, defs);
        assert_eq!(result, Ok(()), "{value}");
    }
}

#[test]
fn the_schema_rejects_what_it_should() {
    let home = Home::new();
    let schema = home.run(&["--schema"]).json_lines();
    let good = home.run(&["clean", "--json"]).json();
    for (key, bad) in [
        ("schema_version", json!(2)),
        ("kind", json!("run")),
        ("removed", json!(-1)),
        ("ok", json!("yes")),
    ] {
        let mut value = good.clone();
        value[key] = bad;
        assert!(check(&schema, &value, &schema["$defs"]).is_err(), "{value}");
    }
}

#[test]
fn documents_quote_the_real_output() {
    let home = Home::new();
    let guide = home.run(&["agent-guide"]).out;
    let readme = fs::read_to_string(root("README.md")).unwrap();
    assert!(
        readme.contains(guide.trim()),
        "README.md: update the agent snippet"
    );
    let help = home.run(&["--help"]).out;
    assert!(help.lines().count() <= 30 && help.lines().all(|l| l.len() <= 100));
    assert_eq!(home.run(&[]).out, help);
    // What each command takes besides the options of a run.
    for (command, flags) in [
        ("clean", &["--older-than-hours", "--log-dir", "--json"][..]),
        ("config", &["--show", "--json"]),
        ("inspect", &["--json", "--max-lines", "--preset"]),
    ] {
        for text in [&help, &readme] {
            let start = format!("runtee {command} ");
            let line = text.lines().find(|l| l.trim_start().starts_with(&start));
            let line = line.unwrap();
            assert!(flags.iter().all(|f| line.contains(f)), "{line}");
        }
        let llms = fs::read_to_string(root("llms.txt")).unwrap();
        assert!(llms.contains(&format!("runtee {command} ")), "{command}");
    }
    for flag in [
        "--max-lines",
        "--preset",
        "--timeout",
        "--kill-after",
        "--log-dir",
        "--label",
    ] {
        assert!(help.contains(flag) && readme.contains(flag), "{flag}");
    }
}

#[test]
fn every_exit_code_of_runtee_is_documented() {
    let readme = fs::read_to_string(root("README.md")).unwrap();
    for code in [2, 3, 124, 125, 126, 127] {
        assert!(readme.contains(&format!("| `{code}` |")), "{code}");
    }
}

trait Pretty {
    fn json_lines(&self) -> Value;
}

impl Pretty for common::Ran {
    /// The schema is the one output that spans several lines.
    fn json_lines(&self) -> Value {
        serde_json::from_str(&self.out).unwrap()
    }
}
