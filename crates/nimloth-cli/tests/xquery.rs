//! Runs the program: `nimloth xquery`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

struct Files(PathBuf);

impl Files {
    fn new(name: &str) -> Files {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        for (file, text) in [
            (
                "main.xq",
                "import module namespace l = 'urn:l' at 'sub/lib.xqm'; declare variable $a external := 1; \
                declare variable $l:b as xs:integer external := 2; <o>{name(*), $a, $l:b, l:x()}</o>",
            ),
            ("sub/lib.xqm", "module namespace l = 'urn:l'; declare function l:x() { string(doc('../in.xml')/*/@x) };"),
            ("uses.xq", "import module namespace l = 'urn:l'; l:x()"),
            ("says.xq", "trace(1, 'l')"),
            ("loop.xq", "count((1 to 10000000) ! (. + 1))"),
            ("bad.xq", "1,\n2 +"),
            ("typed.xq", "import schema ''; /r/n instance of element(n, xs:int)"),
            (
                "latin.xq",
                "declare namespace output = 'http://www.w3.org/2010/xslt-xquery-serialization'; \
                declare option output:encoding 'ISO-8859-1'; <a>\u{E4}\u{20AC}</a>",
            ),
            (
                "s.xsd",
                "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:element name='r'><xs:complexType><xs:sequence>\
                <xs:element name='n' type='xs:int'/></xs:sequence><xs:attribute name='x'/></xs:complexType></xs:element></xs:schema>",
            ),
            ("in.xml", "<r x='y'><n>1</n></r>"),
        ] {
            std::fs::write(dir.join(file), text).unwrap();
        }
        std::fs::write(dir.join("encoded.xq"), b"xquery encoding 'iso-8859-1'; string-to-codepoints('\xE4')").unwrap();
        Files(dir)
    }

    fn bytes(&self, arguments: &[&str], input: &str) -> (i32, Vec<u8>, String) {
        let mut child = Command::new(env!("CARGO_BIN_EXE_nimloth"))
            .args(arguments)
            .current_dir(&self.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        let output = child.wait_with_output().unwrap();
        (output.status.code().unwrap(), output.stdout, String::from_utf8(output.stderr).unwrap().replace("\r\n", "\n"))
    }

    /// Exit status, standard output and standard error.
    fn run(&self, arguments: &str) -> (i32, String, String) {
        let arguments: Vec<&str> = arguments.split(' ').filter(|a| !a.is_empty()).collect();
        let (status, output, error) = self.bytes(&arguments, "");
        (status, String::from_utf8(output).unwrap(), error)
    }

    #[track_caller]
    fn gives(&self, arguments: &str, expected: &str) {
        assert_eq!(self.run(arguments), (0, expected.to_owned(), String::new()), "{arguments}");
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn querying() {
    let files = Files::new("xquery-querying");
    files.gives("xquery main.xq in.xml", "<o>r 1 2 y</o>");
    files.gives("xquery -v a=5 -n l=urn:l --var l:b=6 main.xq in.xml", "<o>r 5 6 y</o>");
    files.gives("xquery -v Q{urn:l}b=7 main.xq in.xml", "<o>r 1 7 y</o>");
    files.gives("xquery -q 1+1", "2");
    files.gives("xquery --query count(//n) in.xml", "1");
    files.gives("xquery -n p=urn:p -q namespace-uri(<p:a/>)", "urn:p");
    files.gives("xquery -m urn:l=sub/lib.xqm uses.xq", "y");
    files.gives("xquery -s s.xsd typed.xq in.xml", "true");
    files.gives("xquery encoded.xq", "228");
    let load = ["xquery", "-m", "urn:l=sub/lib.xqm", "-q", "load-xquery-module('urn:l')?functions?*?0()"];
    assert_eq!(files.bytes(&load, "").1, b"y");
    assert_eq!(files.bytes(&["xquery", "-", "in.xml"], "/r/n").1, b"<n>1</n>");
    assert_eq!(files.bytes(&["xquery", "-q", "name(*)", "-"], "<q/>").1, b"q");
    assert_eq!(files.bytes(&["xquery", "latin.xq"], "").1, b"<a>\xE4&#x20AC;</a>");
    files.gives("xquery -o out/a.xml main.xq in.xml", "");
    assert_eq!(std::fs::read_to_string(files.0.join("out/a.xml")).unwrap(), "<o>r 1 2 y</o>");
    assert!(files.run("xquery --explain -q 1+(2,3)[1]").1.contains('2'));
    // The functions for other languages are there in every command.
    let load = "string(load-xquery-module('urn:l', map{'location-hints':'sub/lib.xqm'})?functions?*?0())";
    assert_eq!(files.bytes(&["xpath", load], "").1.trim_ascii(), b"y");
}

#[test]
fn messages_and_errors() {
    let files = Files::new("xquery-messages");
    assert_eq!(files.run("xquery says.xq"), (0, "1".to_owned(), "trace: l: (1)\n".to_owned()));
    let (status, _, error) = files.run("xquery bad.xq");
    assert!(status == 1 && error.contains("[XPST0003]") && error.contains("line 2"), "{error}");
    let (status, _, error) = files.run("xquery --max-steps 10000 loop.xq");
    assert!(status == 1 && error.contains("steps"), "{error}");
    for (status, arguments) in [
        (2, "xquery"),
        (2, "xquery a b c"),
        (2, "xquery -q 1 b c"),
        (2, "xquery - -"),
        (2, "xquery --other x"),
        (2, "xquery -v a main.xq"),
        (2, "xquery -v q:a=1 main.xq"),
        (2, "xquery -v none=1 main.xq in.xml"),
        (2, "xquery -m urn:l uses.xq"),
        (2, "xquery --max-steps 0 main.xq"),
        (3, "xquery none.xq"),
        (3, "xquery main.xq none.xml"),
        (3, "xquery main.xq main.xq"),
        (1, "xquery uses.xq"),
        (1, "xquery -v Q{urn:l}b=x main.xq in.xml"),
    ] {
        let (found, _, error) = files.run(arguments);
        assert!(found == status && !error.is_empty(), "{arguments}: {found} {error}");
    }
    assert!(files.run("help xquery").1.contains("--module"));
}

#[test]
fn versions_of_xml() {
    let files = Files::new("xquery-versions");
    std::fs::write(files.0.join("later.xq"), b"<a>\x07{ string-to-codepoints('\xC2\x85') }</a>").unwrap();
    files.gives("xquery --xml-version 1.1 later.xq", "<a>&#x7;10</a>");
    files.gives("xquery --xml-version 1.0 encoded.xq", "228");
    for (status, arguments, message) in [
        (1, "xquery later.xq", "FOUT1190"),
        (2, "xquery --xml-version 1.2 later.xq", "1.0 or 1.1"),
        (2, "xpath --xml-version x 1", "1.0 or 1.1"),
        (2, "xslt --xml-version 2 a.xsl", "1.0 or 1.1"),
        (1, "xpath codepoints-to-string(7)", "FOCH0001"),
    ] {
        let (found, _, error) = files.run(arguments);
        assert!(found == status && error.contains(message), "{arguments}: {found} {error}");
    }
    assert_eq!(files.run("xpath --xml-version 1.1 codepoints-to-string(7)").1.trim_end(), "\u{7}");
    let (status, out, _) =
        files.run("xpath --xml-version 1.1 --encoding US-ASCII parse-xml('<?xml\nversion=\"1.1\"?><a>&#x7;</a>')");
    assert_eq!((status, out.trim_end()), (0, "<?xml version=\"1.1\" encoding=\"US-ASCII\"?><a>&#x7;</a>"));
    let sheet = "<o xsl:version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>\
        <xsl:value-of select='string-to-codepoints(codepoints-to-string(7))'/></o>";
    std::fs::write(files.0.join("later.xsl"), sheet).unwrap();
    assert!(files.run("xslt --xml-version 1.1 later.xsl in.xml").1.contains("<o>7</o>"));
    assert!(files.run("xslt later.xsl in.xml").2.contains("FOCH0001"));
}

/// What was ignored without a word, or did something else than expected.
#[test]
fn arguments_that_mean_something() {
    let files = Files::new("xquery-arguments");
    files.gives("xquery -o - uses.xq -m urn:l=sub/lib.xqm", "y");
    assert!(!files.0.join("-").exists());
    // A schema is checked also if nothing is validated.
    std::fs::write(
        files.0.join("bad.xsd"),
        "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:element name='r' type='q'/></xs:schema>",
    )
    .unwrap();
    let (status, _, error) = files.run("xquery -s bad.xsd -q 1");
    assert!(status == 3 && error.contains("src-resolve"), "{error}");
    files.gives("xquery -s s.xsd -q 1", "1");
}

/// Environment variables that are not Unicode are not available, and do no harm.
#[test]
fn environment_variables_that_are_not_unicode() {
    #[cfg(windows)]
    let odd = std::os::windows::ffi::OsStringExt::from_wide(&[97, 0xD800, 98]);
    #[cfg(unix)]
    let odd = std::os::unix::ffi::OsStringExt::from_vec(vec![97, 0xFF, 98]);
    #[cfg(any(windows, unix))]
    {
        let odd: std::ffi::OsString = odd;
        let run = |query: &str| {
            let mut command = Command::new(env!("CARGO_BIN_EXE_nimloth"));
            command.args(["xquery", "-q", query]).env("NIMLOTH_ODD", &odd).env("NIMLOTH_EVEN", "1").env(&odd, "2");
            let output = command.output().unwrap();
            (output.status.code(), String::from_utf8(output.stdout).unwrap())
        };
        assert_eq!(run("1 + 1"), (Some(0), "2".to_owned()));
        let query = "environment-variable('NIMLOTH_EVEN'), count(environment-variable('NIMLOTH_ODD'))";
        assert_eq!(run(query), (Some(0), "1 0".to_owned()));
        assert_eq!(run("available-environment-variables() = 'NIMLOTH_ODD'"), (Some(0), "false".to_owned()));
    }
}

/// What is left out of an imported schema is said once.
#[test]
fn warnings_about_schemas() {
    let files = Files::new("xquery-warnings");
    let schema = "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:simpleType name='t'><xs:restriction base='xs:int'>\
        <m:odd xmlns:m='urn:m'/></xs:restriction></xs:simpleType></xs:schema>";
    std::fs::write(files.0.join("odd.xsd"), schema).unwrap();
    std::fs::write(files.0.join("odd.xq"), "import schema '' at 'odd.xsd'; 1").unwrap();
    std::fs::write(files.0.join("given.xq"), "import schema ''; 1").unwrap();
    for arguments in ["xquery odd.xq", "xquery -s odd.xsd given.xq", "xquery -s odd.xsd -q 1"] {
        let (status, output, error) = files.run(arguments);
        let is_asked = !arguments.ends_with("-q 1");
        assert_eq!(
            (status, output.as_str(), error.lines().count()),
            (0, "1", usize::from(is_asked)),
            "{arguments}: {error}"
        );
        assert_eq!(
            error.starts_with("warning: ") && error.contains("the type t is not in the schema"),
            is_asked,
            "{error}"
        );
    }
}
