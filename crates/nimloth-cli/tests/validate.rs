//! Runs the program: `nimloth validate` and `nimloth xpath --schema`.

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
            (
                "sub/v.xsd",
                "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:element name='v' type='xs:int'/></xs:schema>",
            ),
            (
                "located.xml",
                "<v xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance' xsi:noNamespaceSchemaLocation='sub/v.xsd'>x</v>",
            ),
        ] {
            std::fs::write(dir.join(file), text).unwrap();
        }
        Files(dir)
    }

    /// Exit status, standard output and standard error.
    fn run(&self, arguments: &str, input: &str) -> (i32, String, String) {
        let (status, output, error) = self.bytes(arguments, input);
        (status, String::from_utf8(output).unwrap().replace("\r\n", "\n"), error)
    }

    fn bytes(&self, arguments: &str, input: &str) -> (i32, Vec<u8>, String) {
        let mut child = Command::new(env!("CARGO_BIN_EXE_nimloth"))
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
        let error = String::from_utf8(output.stderr).unwrap().replace("\r\n", "\n");
        (output.status.code().unwrap(), output.stdout, error)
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
    assert!(out.contains("(at /r/n[2], line 1)") && out.ends_with("ok.xml: valid\n"), "{out}");
    // What is not shown is not kept secret.
    let (status, out, error) = run("-s s.xsd --max-errors 1 no.xml");
    assert_eq!((status, out.lines().count()), (1, 1), "{out}");
    assert_eq!(error, "note: no.xml: there are more violations (see --max-errors)\n");
    assert_eq!(run("-s s.xsd --max-errors 2 no.xml").2, "");
    assert_eq!(run("-q -s s.xsd --max-errors 1 no.xml"), (1, String::new(), String::new()));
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
fn against_the_dtd() {
    let files = Files::new("cli-dtd");
    std::fs::write(files.0.join("v.dtd"), "<!ELEMENT v (w?)>").unwrap();
    std::fs::write(files.0.join("d.xml"), "<!DOCTYPE v SYSTEM 'v.dtd'><v/>").unwrap();
    let run =
        |arguments: &str| files.run(&format!("validate {arguments}"), "<!DOCTYPE v SYSTEM 'v.dtd'>\n<v><w/>x</v>");
    assert_eq!(run("--dtd --entities . d.xml"), (0, "d.xml: valid\n".into(), String::new()));
    let (status, out, _) = run("--dtd --entities . - d.xml ok.xml");
    assert_eq!((status, out.lines().count()), (1, 4), "{out}");
    assert!(out.starts_with("-: Element Valid: ") && out.contains("(line 2, column 4)"), "{out}");
    assert!(out.contains("ok.xml: Document Type Declaration: "), "{out}");
    let (status, out, error) = run("--dtd --entities . --max-errors 1 -");
    assert!(status == 1 && out.lines().count() == 1 && error.contains("more violations"), "{out}{error}");
    assert_eq!(run("--dtd --entities . --max-errors 1 ok.xml").2, "");
    // The DTD is needed, and only read with permission.
    let (status, out, error) = run("--dtd d.xml");
    assert!(status == 3 && out.is_empty() && error.contains("NMLT0002"), "{out}{error}");
    for wrong in [
        "--dtd",
        "--dtd -s s.xsd d.xml",
        "--dtd --use-locations d.xml",
        "--dtd --lax d.xml",
        "--dtd --allow-undeclared d.xml",
    ] {
        assert_eq!(run(wrong).0, 2, "{wrong}");
    }
}

#[test]
fn locations() {
    let files = Files::new("cli-locations");
    let good =
        "<v xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance' xsi:noNamespaceSchemaLocation='sub/v.xsd'>1</v>";
    let run = |arguments: &str| files.run(&format!("validate {arguments}"), good);
    let (status, out, _) = run("--use-locations located.xml -");
    assert!(status == 1 && out.contains("located.xml: cvc-") && out.ends_with("-: valid\n"), "{out}");
    // The schemas of the user come first, and without the option alone.
    assert!(run("-s s.xsd --use-locations located.xml").1.contains("cvc-elt.1"));
    assert!(run("-s s.xsd located.xml").1.contains("cvc-elt.1"));
    // Without a schema nothing is declared.
    assert_eq!(run("--use-locations ok.xml").0, 1);
    assert_eq!(run("--use-locations located.xml").2, "");
    // What is missing is named, once.
    let xsi = "xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance'";
    let bad = format!(
        "<v {xsi} xsi:noNamespaceSchemaLocation='none.xsd' xsi:schemaLocation='urn:a a.xsd'><w xsi:noNamespaceSchemaLocation='none.xsd'/></v>"
    );
    let (status, out, error) = files.run("validate --use-locations -", &bad);
    assert!(status == 1 && out.contains("-: cvc-"), "{status} {out}");
    assert_eq!(
        error,
        "warning: src-resolve: there is no schema document 'a.xsd' for 'urn:a' (at /v)\nwarning: src-resolve: there is no schema document 'none.xsd' for no namespace (at /v)\n"
    );
    // Those of the user cover it.
    let (_, _, error) = files
        .run("validate -s s.xsd --use-locations -", &format!("<v {xsi} xsi:noNamespaceSchemaLocation='none.xsd'/>"));
    assert_eq!(error, "");
}

#[test]
fn usage_errors() {
    let files = Files::new("cli-usage");
    for arguments in [
        "ok.xml",
        "--use-locations",
        "-s",
        "-s s.xsd --max-errors 0",
        "-s s.xsd --max-errors x",
        "-s s.xsd --max-steps 0",
        "-s s.xsd --max-steps -5",
        "-s - -",
        "--schematron r.sch --lax ok.xml",
        "--schematron r.sch --allow-undeclared ok.xml",
        "--nope -s s.xsd",
    ] {
        let (status, out, error) = files.run(&format!("validate {arguments}"), "");
        assert!(status == 2 && out.is_empty() && !error.is_empty(), "{arguments}: {status} {out} {error}");
    }
    let (status, out, _) = files.run("validate --help", "");
    assert!(status == 0 && out.contains("USAGE"));
    // The same mistakes with other commands.
    for arguments in [
        "xpath -n =u 1",
        "xpath -n xml=u 1",
        "xpath -v =1 1",
        "xpath -v p:a=1 1",
        "xpath --allow-undeclared 1 ok.xml",
        "xpath --no-fixup 1 ok.xml",
        "xquery -n xml=u -q 1",
        "xquery -n p -q 1",
        "validate -s s.xsd --no-fixup ok.xml",
    ] {
        let (status, out, error) = files.run(arguments, "");
        assert!(status == 2 && out.is_empty() && error.contains("for usage"), "{arguments}: {status} {out} {error}");
    }
    // Prefixes can be declared after the names that have them.
    assert_eq!(files.run("xpath -v p:a=1 $p:a -n p=urn:p", "").1.trim(), "1");
}

/// Errors in queries have a column, and a query without a file is in none.
#[test]
fn places_of_errors() {
    let files = Files::new("cli-places");
    std::fs::write(files.0.join("q.xq"), "1,\n  1 +").unwrap();
    assert!(files.run("xquery -q 1+", "").2.contains(" (line 1, column 3)\n"));
    let error = files.run("xquery q.xq", "").2;
    assert!(error.contains(" (line 2, column 6 of file:") && error.contains("q.xq)\n"), "{error}");
}

#[test]
fn schemas_written_for_xsd_1_0() {
    let files = Files::new("undeclared");
    let schema = "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'>
      <xs:complexType name='b'><xs:sequence><xs:any/></xs:sequence></xs:complexType>
      <xs:element name='r'><xs:complexType><xs:complexContent><xs:restriction base='b'><xs:sequence>
        <xs:element name='n' type='xs:int'/></xs:sequence></xs:restriction></xs:complexContent></xs:complexType></xs:element>
      </xs:schema>";
    std::fs::write(files.0.join("old.xsd"), schema).unwrap();
    std::fs::write(files.0.join("one.xml"), "<r><n>1</n></r>").unwrap();
    let (status, _, error) = files.run("validate --schema old.xsd one.xml", "");
    assert_eq!(status, 3, "{error}");
    let (status, output, error) = files.run("validate --allow-undeclared --schema old.xsd one.xml", "");
    assert_eq!((status, output.as_str()), (0, "one.xml: valid\n"));
    assert!(error.starts_with("warning: cos-content-act-restrict"), "{error}");
    let (status, output, error) = files.run("xpath --allow-undeclared --schema old.xsd data(//n)+1 one.xml", "");
    assert_eq!((status, output.as_str()), (0, "2\n"), "{error}");
    assert!(error.starts_with("warning: "), "{error}");
}

#[test]
fn xpath_with_a_schema() {
    let files = Files::new("cli-xpath");
    let sum = "sum(//n[.instance$of$element(*,small)])".replace('$', " ");
    let run = |schema: &[&str], input: &str| {
        let mut arguments = vec!["xpath"];
        arguments.extend(schema);
        arguments.extend([sum.as_str(), input]);
        let output =
            Command::new(env!("CARGO_BIN_EXE_nimloth")).args(arguments).current_dir(&files.0).output().unwrap();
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

#[test]
fn step_limits_for_reading() {
    let files = Files::new("cli-steps-reading");
    let large = format!("<r>{}</r>", "<n>1</n>".repeat(20_000));
    let (status, out, error) = files.run("xpath --max-steps 10000 1 -", &large);
    assert!(status != 0 && out.is_empty() && error.contains("XPDY0130"), "{status} {out} {error}");
    assert_eq!(files.run("xpath --max-steps 1000000 count(//n) -", &large).1.trim(), "20000");
    let types: String = (0..5_000).map(|i| format!("<xs:element name='e{i}' type='xs:int'/>")).collect();
    let schema = format!("<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'>{types}</xs:schema>");
    let (status, _, error) = files.run("validate -s - --max-steps 15000", &schema);
    assert!(status == 3 && error.contains("XPDY0130"), "{status} {error}");
    assert_eq!(files.run("validate -s - --max-steps 1000000", &schema).0, 0);
}

#[test]
fn encodings() {
    let files = Files::new("cli-encodings");
    let input = "<r a='\u{FC}'>\u{20AC}</r>";
    let (status, out, _) = files.bytes("xpath --encoding ISO-8859-1 / -", input);
    assert_eq!(status, 0);
    assert_eq!(out, b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><r a=\"\xFC\">&#x20AC;</r>\n");
    assert_eq!(files.bytes("xpath --encoding UTF-16 1", "").1, [0xFE, 0xFF, 0, b'1', 0, b'\n']);
    assert_eq!(files.bytes("xpath --encoding UTF-16LE --bom 1", "").1, [b'1', 0, b'\n', 0]);
    assert_eq!(files.bytes("xpath --bom 1,2", "").1, b"\xEF\xBB\xBF1\n2\n");
    assert_eq!(files.bytes("xpath --encoding US-ASCII string(/),1 -", "<r>a</r>").1, b"a\n1\n");
    let (status, out, error) = files.bytes("xpath --encoding US-ASCII string(/) -", input);
    assert!(status == 1 && out.is_empty() && error.contains("SERE0008"), "{status} {error}");
    let (status, _, error) = files.run("xpath --encoding EBCDIC 1", "");
    assert!(status == 2 && error.contains("unknown encoding"), "{status} {error}");
}

#[test]
fn traces_go_to_standard_error() {
    let files = Files::new("cli-trace");
    let (status, out, error) = files.run("xpath sum(trace((1,2),'n')),trace(/r) -", "<r/>");
    assert_eq!((status, out.as_str(), error.as_str()), (0, "3\n<r/>\n", "trace: n: (1, 2)\ntrace: (<r/>)\n"));
}

#[test]
fn external_entities() {
    let files = Files::new("cli-entities");
    let parts = files.0.join("parts");
    std::fs::create_dir_all(&parts).unwrap();
    std::fs::write(parts.join("n.xml"), "<n>7</n>").unwrap();
    std::fs::write(parts.join("x.dtd"), "<!ENTITY small 'small'><!ATTLIST r a CDATA 'b'>").unwrap();
    let document = "<!DOCTYPE r [<!ENTITY n SYSTEM 'parts/n.xml'><!ENTITY o SYSTEM 'ok.xml'>]><r>&n;</r>";
    std::fs::write(files.0.join("e.xml"), document).unwrap();
    let schema = "<!DOCTYPE xs:schema SYSTEM 'parts/x.dtd'><xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'>\
                  <xs:include schemaLocation='t.xsd'/><xs:element name='n' type='&small;'/></xs:schema>";
    std::fs::write(files.0.join("e.xsd"), schema).unwrap();
    // Only on request, and only from the directory.
    let (status, _, error) = files.run("xpath string(/) e.xml", "");
    assert!(status != 0 && error.contains("NMLT0002"), "{error}");
    let (status, out, error) = files.run("xpath --entities parts string(/) e.xml", "");
    assert_eq!((status, out.trim(), error.as_str()), (0, "7", ""));
    assert_eq!(files.run("xpath --entities parts string(/) -", document).1.trim(), "7");
    assert_eq!(files.run("xpath --entities parts doc('e.xml')//n/string()", "").1.trim(), "7");
    let (status, _, error) = files.run("xpath --entities parts /r -", &document.replace("&n;", "&o;"));
    assert!(status != 0 && error.contains("NMLT0004"), "{error}");
    let (status, _, error) = files.run("xpath --entities none 1", "");
    assert!(status != 0 && error.contains("NMLT0004"), "{error}");
    assert_ne!(files.run("validate -s e.xsd parts/n.xml", "").0, 0);
    assert_eq!(files.run("validate -s e.xsd --entities parts parts/n.xml", "").1, "parts/n.xml: valid\n");
    assert_ne!(files.run("validate -s s.xsd e.xml", "").0, 0);
    assert_eq!(files.run("validate -s s.xsd --entities parts e.xml", "").1, "e.xml: valid\n");
}

#[test]
fn white_space_in_element_content() {
    let files = Files::new("cli-whitespace");
    std::fs::write(files.0.join("w.xml"), "<!DOCTYPE a [<!ELEMENT a (b)*><!ELEMENT b ANY>]><a> <b> </b> </a>").unwrap();
    for (command, skipped) in [
        ("xpath --skip-whitespace string-length(.) w.xml", "1"),
        ("xpath --skip-whitespace string-length(doc('w.xml')) w.xml", "1"),
        ("xquery --skip-whitespace -q string-length(.) w.xml", "1"),
    ] {
        assert_eq!(files.run(command, "").1.trim(), skipped, "{command}");
        assert_eq!(files.run(&command.replace("--skip-whitespace ", ""), "").1.trim(), "3", "{command}");
    }
}

#[test]
fn inclusions() {
    let files = Files::new("cli-xinclude");
    let parts = files.0.join("parts");
    std::fs::create_dir_all(&parts).unwrap();
    std::fs::write(parts.join("n.xml"), "<n>7</n>").unwrap();
    std::fs::write(files.0.join("secret.txt"), "secret").unwrap();
    let xi = |attributes: &str, fallback: &str| {
        format!("<r xmlns:xi='http://www.w3.org/2001/XInclude'><xi:include {attributes}>{fallback}</xi:include></r>")
    };
    std::fs::write(files.0.join("i.xml"), xi("href='parts/n.xml'", "")).unwrap();
    // Only on request.
    assert_eq!(files.run("xpath --entities parts count(//n) i.xml", "").1.trim(), "0");
    let rule = "<assert test='false()'>[<value-of select=\"string(doc('i.xml'))\"/>]</assert>";
    std::fs::write(
        files.0.join("reads.sch"),
        format!("<schema xmlns='http://purl.oclc.org/dsdl/schematron'><pattern><rule context='/*'>{rule}</rule></pattern></schema>"),
    )
    .unwrap();
    for (options, found) in [("", "[]"), (" --entities parts --xinclude", "[7]")] {
        let (status, out, error) = files.run(&format!("validate --schematron reads.sch{options} ok.xml"), "");
        assert!(status == 1 && out.contains(found), "{options}: {out}{error}");
    }
    for (arguments, expected) in [
        ("xpath --entities parts --xinclude count(//n) i.xml", "1"),
        ("xpath --entities parts --xinclude string(doc('i.xml')) i.xml", "7"),
        ("xquery --entities parts --xinclude -q doc('i.xml')//n/text()", "7"),
        ("xquery --entities parts --xinclude -q //n/text() i.xml", "7"),
        ("validate -s s.xsd --entities parts --xinclude --no-fixup --lax i.xml", "i.xml: valid"),
    ] {
        let (status, out, error) = files.run(arguments, "");
        let out = out.trim_start_matches("<?xml version=\"1.0\" encoding=\"UTF-8\"?>").trim();
        assert_eq!((status, out, error.as_str()), (0, expected, ""), "{arguments}");
    }
    // Only from the directory.
    let outside = xi("href='parts/../secret.txt' parse='text'", "");
    let (status, _, error) = files.run("xpath --entities parts --xinclude string(/) -", &outside);
    assert!(status != 0 && error.contains("NMLT0004") && !error.contains("secret,"), "{error}");
    let fallback = xi("href='secret.txt' parse='text'", "<xi:fallback>none</xi:fallback>");
    assert_eq!(files.run("xpath --entities parts --xinclude string(/) -", &fallback).1.trim(), "none");
    let (status, _, error) = files.run("xpath --entities parts --xinclude string(/) -", &xi("", ""));
    assert!(status != 0 && error.contains("NMLT0009"), "{error}");
    for arguments in
        ["xpath --xinclude 1", "xquery --xinclude -q 1", "xslt --xinclude a.xsl", "validate --xinclude i.xml"]
    {
        let (status, _, error) = files.run(arguments, "");
        assert!(status == 2 && error.contains("--entities"), "{arguments}: {status} {error}");
    }
}

#[test]
fn rules_in_schematron() {
    let files = Files::new("cli-schematron");
    let write = |name: &str, text: &str| std::fs::write(files.0.join(name), text).unwrap();
    write(
        "r.sch",
        "<schema xmlns='http://purl.oclc.org/dsdl/schematron' queryBinding='xslt2'>\
         <phase id='few'><active pattern='a'/></phase><pattern id='a'><include href='sub/rule.sch'/></pattern>\
         <pattern id='b'><rule context='r'><report test='n[2]' flag='warning' role='hint'>several</report></rule></pattern></schema>",
    );
    write(
        "sub/rule.sch",
        "<rule xmlns='http://purl.oclc.org/dsdl/schematron' context='n'>\
         <assert id='max' test='number(.) le number(doc(\"max.xml\"))'>too <emph>large</emph></assert></rule>",
    );
    write("sub/max.xml", "<max>5</max>");
    write("bad.sch", "<schema xmlns='http://purl.oclc.org/dsdl/schematron'><pattern><rule/></pattern></schema>");
    let run = |arguments: &str| files.run(&format!("validate {arguments}"), "<r>\n<n>3</n></r>");
    assert_eq!(run("--schematron r.sch -"), (0, "-: valid\n".into(), String::new()));
    let warning = "ok.xml: [hint, warning] report: several (at /Q{}r[1], line 1)\n";
    let error = "ok.xml: max: too large (at /Q{}r[1]/Q{}n[2], line 1)\n";
    assert_eq!(run("--schematron r.sch ok.xml"), (1, format!("{error}{warning}"), String::new()));
    assert_eq!(run("--schematron r.sch --phase few ok.xml"), (1, error.to_owned(), String::new()));
    assert_eq!(run("--schematron r.sch --allow Warning ok.xml").0, 1);
    assert_eq!(run("--schematron r.sch --allow warning --allow hint -q ok.xml"), (1, String::new(), String::new()));
    write("two.xml", "<r><n>1</n><n>2</n></r>");
    let (status, out, _) = run("--schematron r.sch --allow warning two.xml");
    assert!(status == 0 && out.contains("several") && out.ends_with("two.xml: valid\n"), "{out}");
    let (status, _, error) = run("--schematron r.sch --profile two.xml");
    assert!(status == 1 && error.contains("expression number(.) le") && error.contains("(rule.sch:1)"), "{error}");
    assert_eq!(run("-s s.xsd --profile two.xml").0, 2);
    // What is wrong with the structure is told also if a rule fails.
    write(
        "fails.sch",
        "<schema xmlns='http://purl.oclc.org/dsdl/schematron' queryBinding='xslt2'><pattern><rule context='n'>\
        <assert test='xs:int(.) gt 0'/></rule></pattern><ns prefix='xs' uri='http://www.w3.org/2001/XMLSchema'/></schema>",
    );
    let (status, out, error) = run("--schematron fails.sch -s s.xsd no.xml");
    assert!(status == 3 && out.contains("cvc-datatype-valid") && error.contains("[FORG0001]"), "{out}{error}");
    // A rule that does not apply because of an error can hide something.
    write(
        "context.sch",
        "<schema xmlns='http://purl.oclc.org/dsdl/schematron' queryBinding='xslt2'><pattern><rule context='n[xs:int(.) gt 5]'>\
        <assert test='false()'>large</assert></rule></pattern><ns prefix='xs' uri='http://www.w3.org/2001/XMLSchema'/></schema>",
    );
    let (status, out, error) = run("--schematron context.sch no.xml two.xml");
    assert_eq!((status, out.lines().collect::<Vec<_>>()[1]), (1, "two.xml: valid"), "{out}");
    let warnings: Vec<_> = error.lines().collect();
    assert!(
        warnings.len() == 1
            && warnings[0].starts_with("warning: no.xml: a rule does not apply")
            && error.contains("[FORG0001]"),
        "{error}"
    );
    // Both languages.
    let (status, out, _) = run("--schematron r.sch --phase few -s s.xsd no.xml two.xml");
    assert_eq!((status, out.lines().count()), (1, 5), "{out}");
    let (status, out, error) = run("--schematron r.sch --svrl - ok.xml");
    assert!(
        status == 1 && error.is_empty() && out.starts_with("<?xml ") && out.contains("<svrl:failed-assert"),
        "{out}"
    );
    // What the report does not say is told beside it.
    let both = "--schematron r.sch --phase few -s s.xsd --svrl - no.xml";
    let (status, out, error) = run(both);
    assert!(status == 1 && out.starts_with("<?xml ") && !out.contains("cvc-"), "{out}");
    assert!(error.starts_with("no.xml: ") && error.contains("cvc-datatype-valid"), "{error}");
    assert!(error.lines().all(|line| line.contains("cvc-")), "{error}");
    assert_eq!(run(&format!("-q {both}")).2, "");
    assert_eq!(run("--schematron r.sch --svrl out.svrl -").0, 0);
    assert!(std::fs::read_to_string(files.0.join("out.svrl")).unwrap().contains("<svrl:fired-rule"));
    assert_eq!(run("--schematron r.sch --svrl reports/new/out.svrl -").0, 0);
    assert!(files.0.join("reports/new/out.svrl").exists());
    let (status, _, error) = run("--schematron bad.sch ok.xml");
    assert!(status == 3 && error.contains("'context'") && error.contains("bad.sch"), "{error}");
    let (status, _, error) = run("--schematron r.sch --phase none ok.xml");
    assert!(status == 2 && error.contains("the schema has no phase 'none'"), "{error}");
    assert_eq!(run("--schematron r.sch --max-steps 200 ok.xml").0, 3);
    for usage in ["--phase few -s s.xsd ok.xml", "--schematron r.sch --svrl x", "--schematron r.sch --dtd ok.xml"] {
        assert_eq!(run(usage).0, 2, "{usage}");
    }
}

/// The markup of nodes can have references to what the encoding lacks.
#[test]
fn encodings_of_attributes_and_text() {
    let files = Files::new("cli-encodings-of-nodes");
    let input = "<r xmlns:p='\u{FC}' a='\u{FC}'>\u{A0}<!--c--></r>";
    for (path, expected) in [
        ("/r/@a", "a=\"&#xFC;\"\n"),
        ("/r/text()", "&#xA0;\n"),
        ("/r/namespace::p", "xmlns:p=\"&#xFC;\"\n"),
        ("/r/comment()", "<!--c-->\n"),
    ] {
        let (status, out, error) = files.run(&format!("xpath --encoding US-ASCII {path} -"), input);
        assert_eq!((status, out.as_str()), (0, expected), "{path}: {error}");
    }
}

/// Whatever is wrong with the document to work on, it is an error of the input.
#[test]
fn documents_that_cannot_be_read() {
    let files = Files::new("cli-unreadable");
    let deep = format!("{}{}", "<a>".repeat(5000), "</a>".repeat(5000));
    for input in ["<!DOCTYPE a SYSTEM 'x.dtd'><a>&b;</a>", "<?xml version='1.0' encoding='nix'?><a/>", &deep, "<a>"] {
        assert_eq!(files.run("xpath / -", input).0, 3, "{}", &input[..20.min(input.len())]);
        assert_eq!(files.run("xquery --query . -", input).0, 3);
    }
    assert_eq!(files.run("xpath error() -", "<a/>").0, 1);
}

/// Locations are relative to the document that has them, wherever the program runs.
#[test]
fn locations_in_other_directories() {
    let files = Files::new("cli-locations-below");
    let write = |name: &str, text: &str| std::fs::write(files.0.join(name), text).unwrap();
    let schema =
        |content: &str| format!("<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'>{content}</xs:schema>");
    write(
        "sub/d.xml",
        "<w xmlns:xsi='http://www.w3.org/2001/XMLSchema-instance' xsi:noNamespaceSchemaLocation='w.xsd'>1</w>",
    );
    write("sub/w.xsd", &schema("<xs:include schemaLocation='x.xsd'/><xs:element name='w' type='own'/>"));
    write("sub/x.xsd", &schema("<xs:simpleType name='own'><xs:restriction base='xs:int'/></xs:simpleType>"));
    // Must not be used in its place.
    write("w.xsd", &schema("<xs:element name='w' type='xs:date'/>"));
    let run = |arguments: &str| files.run(&format!("validate {arguments}"), "");
    assert_eq!(run("--use-locations sub/d.xml"), (0, "sub/d.xml: valid\n".into(), String::new()));
    assert_eq!(run("-s sub/w.xsd --use-locations sub/d.xml"), (0, "sub/d.xml: valid\n".into(), String::new()));
}

#[test]
fn standard_input_as_a_schema() {
    let files = Files::new("cli-schema-input");
    let schema = std::fs::read_to_string(files.0.join("t.xsd")).unwrap();
    let (status, out, error) = files.run("xpath -s - 1", &schema);
    assert_eq!((status, out.as_str()), (0, "1\n"), "{error}");
    let (status, out, error) = files.run("xquery -s - -q 1 ok.xml", &schema);
    assert!(status == 3 && out.is_empty() && error.contains("cvc-elt.1"), "{status} {out}{error}");
    let (status, out, error) = files.run("xquery -s - -q 1", &schema);
    assert_eq!((status, out.as_str()), (0, "1"), "{error}");
    for twice in
        ["xpath -s - 1 -", "xquery -s - -q 1 -", "xquery -m urn:m=- -", "xslt -s - a.xsl -", "xslt --package - -"]
    {
        let (status, _, error) = files.run(twice, &schema);
        assert!(status == 2 && error.contains("only be read once"), "{twice}: {status} {error}");
    }
}

/// The URIs of names can have the character that ends names.
#[test]
fn values_for_names_with_uris() {
    let files = Files::new("cli-names");
    assert_eq!(files.run("xpath -v Q{http://x?a=b}n=1=2 $Q{http://x?a=b}n", "").1, "1=2\n");
    let query = "declare\tvariable\t$Q{http://x?a=b}n\texternal;$Q{http://x?a=b}n";
    assert_eq!(files.run(&format!("xquery -v Q{{http://x?a=b}}n=1=2 -q {query}"), "").1, "1=2");
    assert_eq!(files.run("xpath -v Q{x=1 1", "").0, 2);
}

/// Output that gets lost is an error, also the last line.
#[test]
fn output_that_cannot_be_written() {
    let files = Files::new("cli-lost");
    let sheet = "<o xsl:version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform'>1</o>";
    std::fs::write(files.0.join("a.xsl"), sheet).unwrap();
    for arguments in
        ["xpath 1", "xpath 1+1 ok.xml", "xquery -q 1", "xslt a.xsl ok.xml", "validate -s s.xsd ok.xml", "--version"]
    {
        // These cannot be written to: a file that is only open for reading, which the standard library of Rust ignores
        // on Unix, and a socket without a receiver.
        #[cfg(not(unix))]
        let closed = std::fs::File::open(files.0.join("ok.xml")).unwrap();
        #[cfg(unix)]
        let closed = std::os::fd::OwnedFd::from(std::os::unix::net::UnixDatagram::unbound().unwrap());
        let mut program = Command::new(env!("CARGO_BIN_EXE_nimloth"));
        let output = program.args(arguments.split(' ')).current_dir(&files.0).stdout(closed).output().unwrap();
        let error = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(3), "{arguments}: {error}");
        assert!(error.contains("cannot write"), "{arguments}: {error}");
    }
}

/// `--max-errors` is also for the findings of rules. What is not shown counts all the same.
#[test]
fn many_findings() {
    let files = Files::new("cli-many-findings");
    let rules = "<schema xmlns='http://purl.oclc.org/dsdl/schematron' queryBinding='xslt2'><pattern>\
                 <rule context='n'><assert test='false()'>no</assert></rule></pattern></schema>";
    std::fs::write(files.0.join("r.sch"), rules).unwrap();
    std::fs::write(files.0.join("many.xml"), format!("<r>{}</r>", "<n/>".repeat(300))).unwrap();
    for (option, shown) in [("", 100), (" --max-errors 5", 5), (" --max-errors 300", 300)] {
        let (status, output, error) = files.run(&format!("validate --schematron r.sch{option} many.xml"), "");
        assert_eq!((status, output.lines().count()), (1, shown), "{error}");
        assert_eq!(error.contains(&format!("{} more", 300 - shown)), shown < 300, "{error}");
    }
}

/// An argument that is not Unicode is an error, not a panic.
#[test]
#[cfg(any(unix, windows))]
fn arguments_that_are_not_unicode() {
    #[cfg(windows)]
    let name: std::ffi::OsString = std::os::windows::ffi::OsStringExt::from_wide(&[0x61, 0xD800]);
    #[cfg(unix)]
    let name: std::ffi::OsString = std::os::unix::ffi::OsStringExt::from_vec(vec![0x61, 0xFF]);
    let output = Command::new(env!("CARGO_BIN_EXE_nimloth")).arg("validate").arg(name).output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("not valid Unicode"));
}

/// A violation is one line, whatever is in the document.
#[test]
fn violations_with_line_feeds() {
    let files = Files::new("cli-line-feeds");
    std::fs::write(files.0.join("lines.xml"), "<r><n>x\nother.xml: valid\n&#x85;\u{E4}</n></r>").unwrap();
    let (status, output, _) = files.run("validate -s s.xsd lines.xml", "");
    assert_eq!((status, output.lines().count()), (1, 1), "{output}");
    assert!(output.starts_with("lines.xml: ") && output.contains("x\\nother.xml: valid\\n\\u{85}\u{E4}"), "{output}");
}

/// Of several files, the message says which one is wrong, and which options there are.
#[test]
fn messages_name_files_and_options() {
    let files = Files::new("cli-messages");
    let write = |name: &str, text: &str| std::fs::write(files.0.join(name), text).unwrap();
    write("bad.xsl", "<a>\n<b></a>");
    write("e.xml", "<!DOCTYPE r SYSTEM 'x.dtd'>\n<r>&nbsp;</r>");
    for arguments in ["xslt bad.xsl ok.xml", "xpath 1 bad.xsl", "xquery -q 1 bad.xsl", "validate -s bad.xsl ok.xml"] {
        let (status, _, error) = files.run(arguments, "");
        assert!(
            status != 0 && error.contains("(line 2, column ") && error.contains("bad.xsl)\n"),
            "{arguments}: {error}"
        );
    }
    // There the name is in front.
    let (status, out, error) = files.run("validate -s s.xsd bad.xsl", "");
    assert!(status != 0 && out.is_empty() && error.starts_with("error: bad.xsl: [NMLT0003]"), "{error}");
    assert_eq!(error.matches("bad.xsl").count(), 1, "{error}");
    let (status, _, error) = files.run("xpath 1 e.xml", "");
    assert!(
        status != 0 && error.contains("takes --entities DIR, or --skip-entities (line 2, column 10 of "),
        "{error}"
    );
    let (_, _, error) = files.run("xpath 1 -", "<!DOCTYPE r SYSTEM 'x.dtd'>\n<r>&nbsp;</r>");
    assert!(error.contains("--skip-entities (line 2, column 10)\n"), "{error}");
    write("x.xml", "<!DOCTYPE r [<!ENTITY x SYSTEM 'part.xml'>]>\n<r>&x;</r>");
    let error = files.run("xpath 1 x.xml", "").2;
    assert!(
        error.contains("part.xml' is not loaded: that takes --entities DIR, or --skip-entities (line 2, "),
        "{error}"
    );
    // Checking against the DTD needs all of it.
    let error = files.run("validate --dtd e.xml", "").2;
    assert!(error.contains("that takes --entities DIR") && !error.contains("--skip-entities"), "{error}");
    // Files that others refer to.
    let xsd =
        "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:include schemaLocation='bad.xsl'/></xs:schema>";
    write("i.xsd", xsd);
    let sch = "<schema xmlns='http://purl.oclc.org/dsdl/schematron'><include href='bad.xsl'/></schema>";
    write("i.sch", sch);
    write("i.xq", "1,\ndoc('e.xml')");
    for (arguments, place) in [
        ("validate -s i.xsd ok.xml", "bad.xsl)"),
        ("validate --schematron i.sch ok.xml", "bad.xsl)"),
        ("xquery i.xq", "i.xq)\n  caused by: [NMLT0002]"),
    ] {
        let error = files.run(arguments, "").2;
        assert!(error.contains("(line 2, column ") && error.contains(place), "{arguments}: {error}");
    }
    write("none.sch", &sch.replace("bad.xsl", "none.xsl"));
    let error = files.run("validate --schematron none.sch ok.xml", "").2;
    assert!(error.contains("[NMLT0004] cannot read ") && error.contains("none.sch)"), "{error}");
    assert_eq!(error.matches("cannot read").count(), 1, "{error}");
    // The place in a string is not one in the query.
    let text = "<!DOCTYPE r [<!ENTITY x SYSTEM 'part.xml'>]>\n<r>&x;</r>";
    write("p.xq", &format!("1,\n\nparse-xml(\"{}\")", text.replace('&', "&amp;")));
    let error = files.run("xquery p.xq", "").2;
    assert!(error.contains("[NMLT0002]") && error.contains("(XML line 2, column "), "{error}");
    assert!(error.contains("(line 3, column 1 of file:"), "{error}");
    let error = files.run("xquery i.xq", "").2;
    assert!(error.starts_with("error: [NMLT0002] cannot read 'file:") && error.contains("e.xml'"), "{error}");
    // With a directory for entities, there is nothing to add.
    let (_, _, error) = files.run("xpath --entities sub 1 e.xml", "");
    assert!(!error.contains("--skip-entities") && error.contains("x.dtd"), "{error}");
    assert_eq!(files.run("xpath --skip-entities string-length(/) e.xml", "").1, "0\n");
}

/// Many lines are written in blocks, and all of them arrive.
#[test]
fn many_lines() {
    let files = Files::new("cli-lines");
    let (status, out, _) = files.run("xpath (1)to(20000) -", "<r/>");
    let expected: String = (1..=20_000).map(|i| format!("{i}\n")).collect();
    assert!(status == 0 && out == expected);
    // What was found before an error in the end is not shown.
    let (status, out, _) = files.run("xpath 1,error() -", "<r/>");
    assert!(status != 0 && out.is_empty(), "{out}");
}

#[test]
fn diagnostics_of_rules() {
    let files = Files::new("cli-diagnostics");
    let schema = "<schema xmlns='http://purl.oclc.org/dsdl/schematron' queryBinding='xslt2'><pattern><rule context='n'>\
        <assert id='a' test='number(.) lt 5' diagnostics='d e'>too large</assert></rule></pattern><diagnostics>\
        <diagnostic id='d'>it is\n <value-of select='.'/></diagnostic><diagnostic id='e'/></diagnostics></schema>";
    std::fs::write(files.0.join("d.sch"), schema).unwrap();
    let (status, out, error) = files.run("validate --schematron d.sch ok.xml", "");
    assert_eq!(
        (status, out.as_str()),
        (1, "ok.xml: a: too large (at /Q{}r[1]/Q{}n[2], line 1); d: it is 9\n"),
        "{error}"
    );
}
