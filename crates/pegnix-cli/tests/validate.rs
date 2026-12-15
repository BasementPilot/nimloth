//! Runs the program: `pegnix validate` and `pegnix xpath --schema`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

struct Files(PathBuf);

impl Files {
    fn new(name: &str) -> Files {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
        std::fs::create_dir_all(&dir).unwrap();
        for (file, text) in [
            (
                "s.xsd",
                "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:include schemaLocation='t.xsd'/><xs:element name='r'><xs:complexType><xs:sequence><xs:element name='n' type='small' maxOccurs='9'/></xs:sequence></xs:complexType></xs:element></xs:schema>",
            ),
            (
                "t.xsd",
                "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:simpleType name='small'><xs:restriction base='xs:int'><xs:maxInclusive value='9'/></xs:restriction></xs:simpleType></xs:schema>",
            ),
            (
                "bad.xsd",
                "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:element name='r' type='q'/></xs:schema>",
            ),
            ("ok.xml", "<r><n>1</n><n>9</n></r>"),
            ("no.xml", "<r><n>10</n><n>x</n></r>"),
            ("broken.xml", "<r>"),
            ("other.xml", "<x/>"),
        ] {
            std::fs::write(dir.join(file), text).unwrap();
        }
        Files(dir)
    }

    /// Exit status, standard output and standard error.
    fn run(&self, arguments: &str, input: &str) -> (i32, String, String) {
        let mut child = Command::new(env!("CARGO_BIN_EXE_pegnix"))
            .args(arguments.split(' '))
            .current_dir(&self.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // The program may stop before it reads its input.
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        let output = child.wait_with_output().unwrap();
        let text = |bytes| String::from_utf8(bytes).unwrap().replace("\r\n", "\n");
        (output.status.code().unwrap(), text(output.stdout), text(output.stderr))
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn validate() {
    let files = Files::new("cli-validate");
    let run = |arguments: &str| files.run(&format!("validate {arguments}"), "<r><n>3</n></r>");
    assert_eq!(run("-s s.xsd ok.xml -"), (0, "ok.xml: valid\n-: valid\n".into(), String::new()));
    let (status, out, _) = run("--schema s.xsd no.xml ok.xml");
    assert_eq!(status, 1);
    assert_eq!(out.lines().count(), 3, "{out}");
    assert!(out.contains("(at /r/n[2])") && out.ends_with("ok.xml: valid\n"), "{out}");
    assert_eq!(run("-s s.xsd --max-errors 1 no.xml").1.lines().count(), 1);
    assert_eq!(run("-q -s s.xsd no.xml"), (1, String::new(), String::new()));
    assert_eq!(run("-s s.xsd other.xml").0, 1);
    assert_eq!(run("-s s.xsd --lax other.xml").0, 0);
    // Only the schema.
    assert_eq!(run("-s s.xsd"), (0, String::new(), String::new()));
    // Unreadable documents do not hide the result of the others.
    let (status, out, error) = run("-s s.xsd broken.xml none.xml no.xml");
    assert_eq!((status, out.lines().count(), error.lines().count()), (3, 2, 2), "{out}{error}");
    let (status, _, error) = run("-s bad.xsd ok.xml");
    assert!(status == 3 && error.contains("src-resolve"), "{error}");
}

#[test]
fn usage_errors() {
    let files = Files::new("cli-usage");
    for arguments in [
        "ok.xml",
        "-s",
        "-s s.xsd --max-errors 0",
        "-s s.xsd --max-errors x",
        "-s s.xsd --max-steps 0",
        "-s s.xsd --max-steps -5",
        "-s - -",
        "--nope -s s.xsd",
    ] {
        let (status, out, error) = files.run(&format!("validate {arguments}"), "");
        assert!(status == 2 && out.is_empty() && !error.is_empty(), "{arguments}: {status} {out} {error}");
    }
    let (status, out, _) = files.run("validate --help", "");
    assert!(status == 0 && out.contains("USAGE"));
}

#[test]
fn xpath_with_a_schema() {
    let files = Files::new("cli-xpath");
    let sum = "sum(//n[.instance$of$element(*,small)])".replace('$', " ");
    let run = |schema: &[&str], input: &str| {
        let mut arguments = vec!["xpath"];
        arguments.extend(schema);
        arguments.extend([sum.as_str(), input]);
        let output = Command::new(env!("CARGO_BIN_EXE_pegnix")).args(arguments).current_dir(&files.0).output().unwrap();
        (output.status.code().unwrap(), String::from_utf8(output.stdout).unwrap().trim().to_owned())
    };
    assert_eq!(run(&["-s", "s.xsd"], "ok.xml"), (0, "10".into()));
    let (status, out) = run(&["-s", "s.xsd"], "no.xml");
    assert!(status != 0 && out.is_empty(), "{status} {out}");
    assert_ne!(run(&[], "ok.xml").0, 0);
}

#[test]
fn step_limits() {
    let files = Files::new("cli-steps");
    let (status, out, error) = files.run("validate -s s.xsd --max-steps 3 ok.xml", "");
    assert!(status != 0 && out.is_empty() && error.contains("XPDY0130"), "{status} {out} {error}");
    assert_eq!(files.run("validate -s s.xsd --max-steps 100000 ok.xml", "").0, 0);
    let long = "reverse(1\nto\n1000000000)[.=0]";
    let (status, out, error) = files.run(&format!("xpath --max-steps 10000 {long}"), "");
    assert!(status != 0 && out.is_empty() && error.contains("XPDY0130"), "{status} {out} {error}");
    assert_eq!(files.run("xpath --max-steps 10000 sum(1\nto\n10)", "").1.trim(), "55");
    for wrong in ["0", "x", "-1", "99999999999999999999999"] {
        let (status, _, error) = files.run(&format!("xpath --max-steps {wrong} 1"), "");
        assert!(status == 2 && error.contains("positive number"), "{wrong}: {status} {error}");
    }
}
