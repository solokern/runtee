//! Running commands: exit codes, arguments, logs and summaries.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "tests"
)]

mod common;
use common::{Home, Ran};
use serde_json::{Value, json};
use std::{
    ffi::OsStr,
    fs,
    os::unix::{
        ffi::OsStrExt,
        fs::{PermissionsExt, symlink},
    },
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

#[test]
fn exit_codes_pass_through() {
    let home = Home::new();
    for code in [0, 1, 2, 3, 42, 101, 124, 125, 255] {
        let ran = home.script(&[], &format!("exit {code}"));
        assert_eq!(ran.code, code);
        let word = if code == 0 { "PASS sh (" } else { "FAIL sh (" };
        assert!(ran.out.starts_with(word), "{}", ran.out);
        assert!(!ran.out.contains("timed out"));
        assert_eq!(ran.err, "");
    }
    let ran = home.script(&["--json"], "kill -SEGV $$");
    let json = ran.json();
    assert_eq!(
        (ran.code, &json["exit_code"], &json["signal"]),
        (139, &json!(139), &json!(11))
    );
}

#[test]
fn commands_that_cannot_start() {
    let home = Home::new();
    let ran = home.run(&["--", "/no/such/tool", "x"]);
    assert_eq!(ran.code, 127);
    assert!(
        ran.out.contains("cannot run /no/such/tool: No such file"),
        "{}",
        ran.out
    );
    let plain = home.write("work/plain", "x");
    assert_eq!(home.run(&["--", plain.to_str().unwrap()]).code, 126);
}

#[test]
fn arguments_reach_the_command_untouched() {
    let home = Home::new();
    let odd: [&OsStr; 7] = [
        "$HOME".as_ref(),
        "; exit 9".as_ref(),
        "a  b".as_ref(),
        "".as_ref(),
        "--json".as_ref(),
        "--".as_ref(),
        OsStr::from_bytes(b"\xff\xfe"),
    ];
    let mut command = home.command();
    let output = command
        .args(["--", "/usr/bin/printf", "<%s>"])
        .args(odd)
        .output();
    assert!(output.unwrap().status.success());
    let log = fs::read(home.only_log()).unwrap();
    assert_eq!(log, b"<$HOME><; exit 9><a  b><><--json><--><\xff\xfe>");
}

#[test]
fn the_log_is_lossless_and_in_order() {
    let home = Home::new();
    let script = r"printf 'one\n'; printf '\033[31mtwo\033[0m\n' >&2; printf 'three\r\n'";
    let ran = home.script(&[], script);
    let log = home.only_log();
    assert_eq!(
        fs::read(&log).unwrap(),
        b"one\n\x1b[31mtwo\x1b[0m\nthree\r\n"
    );
    let want = format!("last: three\nlog: {} (24 B, 3 lines)\n", log.display());
    assert!(ran.out.ends_with(&want), "{}", ran.out);
}

#[test]
fn stdin_is_passed_on() {
    let home = Home::new();
    let input = home.write("input", "from stdin\n");
    let mut command = home.command();
    command
        .args(["--", "cat"])
        .stdin(fs::File::open(input).unwrap());
    let ran = Ran::new(command.output().unwrap());
    assert!(ran.out.contains("last: from stdin"), "{}", ran.out);
}

#[test]
fn logs_are_private() {
    let home = Home::new();
    fs::create_dir_all(home.log_dir()).unwrap();
    fs::set_permissions(home.log_dir(), fs::Permissions::from_mode(0o755)).unwrap();
    home.script(&[], "umask 0; exit 0");
    assert_eq!(mode(&home.log_dir()), 0o700);
    let log = home.only_log();
    assert_eq!(mode(&log), 0o600);
    assert_eq!(mode(&log.with_extension("meta")), 0o600);
}

#[test]
fn a_linked_log_folder_is_refused() {
    // The link could lead the logs somewhere public.
    let home = Home::new();
    fs::create_dir_all(home.log_dir().parent().unwrap()).unwrap();
    symlink(home.work(), home.log_dir()).unwrap();
    let ran = home.script(&["--json"], "exit 0");
    assert_eq!(
        (ran.code, &ran.json()["error"]["code"]),
        (3, &json!("refused"))
    );
    assert_eq!(fs::read_dir(home.work()).unwrap().count(), 0);
}

#[test]
fn another_log_folder() {
    let home = Home::new();
    let folder = home.0.join("a/b");
    let path = folder.to_str().unwrap();
    let ran = home.script(&["--log-dir", path], "echo hi");
    assert_eq!((ran.code, mode(&folder)), (0, 0o700));
    assert_eq!(home.logs().len(), 0);
    assert!(
        ran.out.contains(&format!("log: {path}/runtee-")),
        "{}",
        ran.out
    );
    // It may be shared on purpose, so nobody changes it behind the owner's back.
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    let ran = home.script(&["--log-dir", path], "echo hi");
    assert_eq!((ran.code, mode(&folder)), (3, 0o755));
    assert!(ran.err.contains("chmod 700"), "{}", ran.err);
}

#[test]
fn a_reader_that_left_does_not_change_the_result() {
    let home = Home::new();
    let mut command = home.command();
    command.args(["--", "/bin/sh", "-c", "sleep 0.3; exit 7"]);
    let mut child = command.stdout(Stdio::piped()).spawn().unwrap();
    drop(child.stdout.take());
    assert_eq!(child.wait().unwrap().code(), Some(7));
}

#[test]
fn a_removed_log_does_not_change_the_result() {
    let home = Home::new();
    let script = format!("echo said; rm {}/*.log; exit 5", home.log_dir().display());
    let ran = home.script(&[], &script);
    assert_eq!(ran.code, 5);
    assert!(ran.out.starts_with("FAIL sh (exit 5"), "{}", ran.out);
    assert!(ran.out.contains("  said\n"), "{}", ran.out);
    assert!(
        ran.err.contains("removed or replaced its log"),
        "{}",
        ran.err
    );
}

#[test]
fn a_swapped_log_is_never_read() {
    let home = Home::new();
    let secret = home.write("secret.txt", "a.c:1:1: error: hunter2\n");
    for link in ["ln -s", "ln"] {
        let script = format!(
            "echo 'b.c:2:2: error: mine'; for l in {}/*.log; do rm $l; {link} {} $l; done; exit 5",
            home.log_dir().display(),
            secret.display()
        );
        for options in [&[][..], &["--json"]] {
            let ran = home.script(options, &script);
            assert_eq!(ran.code, 5);
            assert!(ran.out.contains("mine"), "{}", ran.out);
            assert!(!(ran.out + &ran.err).contains("hunter2"));
        }
    }
}

#[test]
fn a_background_process_neither_blocks_nor_loses_its_log() {
    let home = Home::new();
    let start = Instant::now();
    let ran = home.script(&[], "sleep 5 & echo done");
    assert_eq!(ran.code, 0);
    assert!(start.elapsed() < Duration::from_secs(4));
    let cleaned = home
        .run(&["clean", "--older-than-hours", "0", "--json"])
        .json();
    assert_eq!(
        (&cleaned["removed"], &cleaned["in_use"]),
        (&json!(0), &json!(1))
    );
    assert!(home.only_log().exists());
}

const NOISY_FAILURE: &str = r#"
i=0; while [ $i -lt 2000 ]; do echo "   Compiling crate-$i v1.0.$i (/work/crates/crate-$i)"; i=$((i+1)); done
i=0; while [ $i -lt 40 ]; do echo "src/file$i.c:$i:1: error: problem number $i"; echo "src/file$i.c:$i:1: error: problem number $i"; i=$((i+1)); done
exit 1"#;

#[test]
fn long_failures_are_capped_and_deduplicated() {
    let home = Home::new();
    for max in [3, 4, 5, 15, 30] {
        let ran = home.script(&["--max-lines", &max.to_string()], NOISY_FAILURE);
        assert_eq!(ran.code, 1);
        assert_eq!(ran.out.lines().count(), max, "{}", ran.out);
        assert!(ran.out.contains("src/file0.c:0:1: problem number 0 (x2)\n"));
    }
    let ran = home.script(&[], NOISY_FAILURE);
    assert!(
        ran.out.contains("\n+28 more errors in the log\n"),
        "{}",
        ran.out
    );
    let log = fs::metadata(home.logs().last().unwrap()).unwrap().len();
    assert!(ran.out.len() as u64 * 20 < log);
}

#[test]
fn too_many_errors_to_count() {
    let home = Home::new();
    let script =
        "awk 'BEGIN { for (i = 1; i < 9000; i++) print \"a.c:\" i \": error: e\" i }'; exit 1";
    let ran = home.script(&["--max-lines", "4"], script);
    assert!(ran.out.contains("): 5,100 or more errors\n"), "{}", ran.out);
    let json = home.script(&["--json"], script).json();
    assert_eq!(
        (&json["errors_total"], &json["errors_uncounted"]),
        (&json!(5100), &json!(true))
    );
    let json = home.script(&["--json"], "echo 'a.c:1: error: x'; exit 1");
    assert_eq!(json.json()["errors_uncounted"], json!(false));
    assert!(
        ran.out.contains("\n+5,099 or more errors in the log\n"),
        "{}",
        ran.out
    );
}

#[test]
fn unknown_failures_show_the_end() {
    let home = Home::new();
    let ran = home.script(&[], "for i in 1 2 3; do echo step $i; echo; done; exit 3");
    let lines: Vec<_> = ran.out.lines().skip(1).take(4).collect();
    let title = "no known error format, last output:";
    assert_eq!(lines, [title, "  step 1", "  step 2", "  step 3"]);
}

#[test]
fn a_swallowed_exit_code_is_called_out() {
    let home = Home::new();
    let ran = home.script(&[], "echo '=== 2 failed, 9 passed in 0.10s ==='; exit 0");
    assert!(ran.out.starts_with("PASS sh [pytest] ("), "{}", ran.out);
    assert!(
        ran.out
            .contains("\nnote: exit code 0, but the log reports 2 failed tests\n")
    );
    // The failed tests are there as well, so nobody has to look a second time.
    let script = "echo 'FAILED t.py::test_a - assert 1 == 2'; echo '1 failed in 0.10s'";
    let script = format!("echo '=== short test summary info ==='; {script}");
    let ran = home.script(&[], &script);
    let want = "\nnote: exit code 0, but the log reports 1 failed test\nt.py: test_a: assert 1 == 2\nlog: ";
    assert!(ran.out.contains(want), "{}", ran.out);
    let json = home.script(&["--json"], &script).json();
    assert_eq!(
        (&json["ok"], &json["errors_total"]),
        (&json!(true), &json!(1))
    );
    assert_eq!(json["errors"][0]["test"], "test_a");
}

#[test]
fn long_names_do_not_cost_the_reason() {
    let home = Home::new();
    let folder = "CoreDataStackMigration/".repeat(8);
    let test = "testLightweightMigrationWithSchemaVersion4";
    let reason = "XCTAssertNil failed: \"Error Domain=NSCocoaErrorDomain Code=134140 \"Persistent store migration failed, missing mapping model.\" UserInfo={reason=No mapping model}\"";
    let line = format!("/work/{folder}Tests.swift:142: error: -[App.Tests {test}] : {reason}");
    let ran = home.script(&[], &format!("echo '{line}'; exit 1"));
    let want = format!("/Tests.swift:142: Tests.{test}: {reason}\n");
    assert!(ran.out.contains(&want), "{}", ran.out);
    let json = home.script(&["--json"], &format!("echo '{line}'; exit 1"));
    assert_eq!(json.json()["errors"][0]["message"], json!(reason));
}

#[test]
fn json_has_the_details_of_every_error() {
    let home = Home::new();
    let case = |i| format!("t.ts({i},1): error TS{i}: bad\\n  because {i}\\n");
    let script = format!("printf '{}{}{}'; exit 1", case(1), case(2), case(3));
    let json = home.script(&["--json", "--max-lines", "6"], &script).json();
    let errors = json["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 3);
    for (i, error) in (1..).zip(errors) {
        assert_eq!(error["detail"], json!([format!("because {i}")]));
    }
}

#[test]
fn control_characters_never_reach_the_reader() {
    let home = Home::new();
    // In the name of the file there are also a C1 control and a mark that turns text around.
    let script =
        r"printf 'a\302\233\342\200\256b.c:1:1: error: \033]0;title\007\033[2Jred\b\b\n'; exit 1";
    for options in [&[][..], &["--json"]] {
        let ran = home.script(options, script);
        assert!(ran.out.contains("red"), "{}", ran.out);
        assert!(!ran.out.contains('\u{202e}') && ran.out.contains("ab.c"));
        assert!(
            !ran.out.contains(|c: char| c.is_control() && c != '\n'),
            "{:?}",
            ran.out
        );
    }
}

#[test]
fn paths_below_the_current_folder_are_relative() {
    let home = Home::new();
    let script = "echo \"$PWD/src/a.c:3:9: error: bad\"; exit 1";
    let ran = home.script(&[], script);
    assert!(ran.out.contains("\nsrc/a.c:3:9: bad\n"), "{}", ran.out);
    let errors = &home.script(&["--json"], script).json()["errors"];
    let want = json!([{
        "file": "src/a.c", "line": 3, "column": 9, "test": null,
        "message": "bad", "detail": [], "count": 1
    }]);
    assert_eq!(errors, &want);
}

#[test]
fn parallel_runs_do_not_mix() {
    let home = Home::new();
    std::thread::scope(|scope| {
        for i in 0..12 {
            let home = &home;
            scope.spawn(move || {
                let ran = home.script(&["--json"], &format!("echo mine-{i}; exit {i}"));
                let json = ran.json();
                assert_eq!((ran.code, &json["exit_code"]), (i, &json!(i)));
                let log = fs::read_to_string(json["log"]["path"].as_str().unwrap());
                assert_eq!(log.unwrap(), format!("mine-{i}\n"));
            });
        }
    });
    assert_eq!(home.logs().len(), 12);
}

#[test]
fn labels() {
    let home = Home::new();
    let label =
        |options: &[&str]| -> Value { home.script(options, "exit 0").json()["label"].take() };
    assert_eq!(label(&["--json"]), "sh");
    assert_eq!(
        label(&["--json", "--label", "unit \"q\"\n\u{1b}[31mtests"]),
        "unit \"q\" [31mtests"
    );
}
