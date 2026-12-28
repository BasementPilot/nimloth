//! Runs the program: `nimloth xslt`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

struct Files(PathBuf);

fn sheet(content: &str) -> String {
    format!(
        "<xsl:stylesheet version='3.0' xmlns:xsl='http://www.w3.org/1999/XSL/Transform' xmlns:xs='http://www.w3.org/2001/XMLSchema' \
         xmlns:p='urn:p' exclude-result-prefixes='#all' expand-text='yes'><xsl:output omit-xml-declaration='yes'/>{content}</xsl:stylesheet>"
    )
}

impl Files {
    fn new(name: &str) -> Files {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        for (file, text) in [
            ("main.xsl", sheet("<xsl:import href='sub/lib.xsl'/><xsl:param name='a' select='1'/><xsl:param name='p:b' select='2'/>\
                <xsl:template match='/'><o>{name(*)}{$a}{$p:b}<xsl:call-template name='lib'/></o></xsl:template>\
                <xsl:template match='/' mode='p:m'>mode</xsl:template><xsl:template name='t'>named</xsl:template>\
                <xsl:template name='xsl:initial-template'>initial</xsl:template>")),
            ("sub/lib.xsl", sheet("<xsl:template name='lib'>{doc('../in.xml')/*/@x}</xsl:template>")),
            ("many.xsl", sheet("<xsl:param name='to' select='\"sub/b.xml\"'/><xsl:template match='/'>a<xsl:result-document href='{$to}'><b/></xsl:result-document></xsl:template>")),
            ("says.xsl", sheet("<xsl:template match='/'><xsl:message>hel<b/>lo</xsl:message>{trace(1, 'l')}<xsl:assert test='0'>no</xsl:assert></xsl:template>")),
            ("static.xsl", sheet("<xsl:param name='s' static='yes' select='0'/><xsl:template match='/'><xsl:if test='1' use-when='$s = 7'>seven</xsl:if></xsl:template>")),
            ("loop.xsl", sheet("<xsl:template match='/'>{count((1 to 10000000) ! (. + 1))}</xsl:template>")),
            ("bad.xsl", sheet("<xsl:template match='/'>\n<xsl:if/></xsl:template>")),
            ("uses.xsl", sheet("<xsl:use-package name='urn:lib'/><xsl:template match='/'><xsl:call-template name='x'/></xsl:template>")),
            ("package.xsl", sheet("<xsl:template name='x' visibility='public'>package</xsl:template>").replace("<xsl:stylesheet ", "<xsl:package name='urn:lib' ").replace("</xsl:stylesheet>", "</xsl:package>")),
            ("typed.xsl", sheet("<xsl:import-schema/><xsl:template match='/'>{*/n instance of element(n, xs:int)}</xsl:template>")),
            ("s.xsd", "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:element name='r'><xs:complexType><xs:sequence><xs:element name='n' type='xs:int'/></xs:sequence><xs:attribute name='x'/></xs:complexType></xs:element></xs:schema>".to_owned()),
            ("in.xml", "<r x='y'><n>1</n></r>".to_owned()),
            ("latin.xsl", sheet("<xsl:output encoding='ISO-8859-1'/><xsl:template match='/'><a>\u{E4}\u{20AC}</a></xsl:template>")),
        ] {
            std::fs::write(dir.join(file), text).unwrap();
        }
        Files(dir)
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
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        let output = child.wait_with_output().unwrap();
        (output.status.code().unwrap(), output.stdout, String::from_utf8(output.stderr).unwrap().replace("\r\n", "\n"))
    }

    /// Exit status, standard output and standard error.
    fn run(&self, arguments: &str) -> (i32, String, String) {
        let (status, output, error) = self.bytes(arguments, "");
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
fn transforming() {
    let files = Files::new("xslt-transforming");
    files.gives("xslt main.xsl in.xml", "<o>r12y</o>");
    files.gives("xslt main.xsl", "initial");
    files.gives("xslt -t t main.xsl", "named");
    files.gives("xslt -m p:m -n p=urn:p main.xsl in.xml", "mode");
    files.gives("xslt -m Q{urn:p}m main.xsl in.xml", "mode");
    files.gives("xslt -p a=5 --param Q{urn:p}b=6 main.xsl in.xml", "<o>r56y</o>");
    files.gives("xslt -p s=7 static.xsl in.xml", "seven");
    files.gives("xslt --package package.xsl uses.xsl in.xml", "package");
    files.gives("xslt -s s.xsd typed.xsl in.xml", "true");
    let (status, output, _) = files.bytes("xslt main.xsl -", "<q/>");
    assert_eq!((status, output.as_slice()), (0, b"<o>q12y</o>".as_slice()));
    assert_eq!(files.bytes("xslt latin.xsl in.xml", "").1, b"<a>\xE4&#x20AC;</a>");
}

#[test]
fn writing_files() {
    let files = Files::new("xslt-writing");
    let read = |name: &str| std::fs::read_to_string(files.0.join(name)).ok();
    files.gives("xslt -o out/a.xml many.xsl in.xml", "");
    assert_eq!((read("out/a.xml").as_deref(), read("out/sub/b.xml").as_deref()), (Some("a"), Some("<b/>")));
    // Nothing is written outside of the directory, or without a place.
    for (to, options) in [
        ("../c.xml", "-o out2/a.xml "),
        ("%2e%2e/c.xml", "-o out2/a.xml "),
        ("http://example.com/c", "-o out2/a.xml "),
        ("c.xml", ""),
    ] {
        let (status, output, error) = files.run(&format!("xslt {options}-p to={to} many.xsl in.xml"));
        assert_eq!((status, output.as_str()), (3, ""), "{to}: {error}");
    }
    assert!(read("c.xml").is_none() && read("out2/a.xml").is_none());
}

#[test]
fn messages_and_errors() {
    let files = Files::new("xslt-messages");
    let (status, output, error) = files.run("xslt --assertions says.xsl in.xml");
    assert_eq!((status, output.as_str()), (1, ""));
    assert!(error.contains("message: hel<b/>lo\n") && error.contains("trace: l: (1)\n"), "{error}");
    assert!(error.contains("error: [XTMM9001]"), "{error}");
    assert_eq!(files.run("xslt says.xsl in.xml").0, 0);
    let (status, output, error) = files.run("xslt --profile main.xsl in.xml");
    assert!(status == 0 && output.starts_with("<o>"), "{output}");
    assert!(error.contains("template lib (lib.xsl:") && error.contains("expression doc("), "{error}");
    let (status, _, error) = files.run("xslt bad.xsl in.xml");
    assert!(status == 1 && error.contains("[XTSE0010]") && error.contains("line 2 of file:"), "{error}");
    let (status, _, error) = files.run("xslt --max-steps 10000 loop.xsl in.xml");
    assert!(status == 1 && error.contains("steps"), "{error}");
    for (status, arguments) in [
        (2, "xslt"),
        (2, "xslt a b c"),
        (2, "xslt - -"),
        (2, "xslt --other x"),
        (2, "xslt -p a main.xsl"),
        (2, "xslt -t q:t main.xsl"),
        (2, "xslt -t t -m m main.xsl in.xml"),
        (2, "xslt --max-steps 0 main.xsl"),
        (3, "xslt none.xsl"),
        (3, "xslt main.xsl none.xml"),
        (1, "xslt -t none main.xsl"),
        (1, "xslt in.xml in.xml"),
    ] {
        let (found, _, error) = files.run(arguments);
        assert!(found == status && !error.is_empty(), "{arguments}: {found} {error}");
    }
    assert!(files.run("help xslt").1.contains("--initial-template"));
}

#[test]
fn unknown_entities() {
    let files = Files::new("xslt-entities");
    std::fs::write(files.0.join("e.xml"), "<!DOCTYPE r SYSTEM 'none.dtd'><r>a&b;</r>").unwrap();
    std::fs::write(files.0.join("text.xsl"), sheet("<xsl:template match='/'>{.}{doc('e.xml')}</xsl:template>"))
        .unwrap();
    let (status, _, errors) = files.run("xslt text.xsl e.xml");
    assert!(status != 0 && errors.contains("NMLT0002"), "{errors}");
    let warning = "warning: the entity 'b' is not known and was left out\n";
    let expected = (0, "aa".to_owned(), warning.to_owned());
    assert_eq!(files.run("xslt --skip-entities text.xsl e.xml"), expected);
    let (status, _, errors) = files.run("validate --dtd --skip-entities e.xml");
    assert!(status == 2 && errors.contains("--skip-entities"), "{errors}");
    let (status, output, errors) = files.run("xpath --skip-entities string(doc('e.xml')/r) e.xml");
    assert_eq!((status, output.trim(), errors.as_str()), (0, "a", warning));
    // Documents that only programs read.
    let (status, output, errors) = files.run("xpath --skip-entities string(doc('e.xml')/r)");
    assert_eq!((status, output.trim(), errors.as_str()), (0, "a", warning));
    assert_eq!(files.run("xquery --skip-entities -q doc('e.xml')/r/text()").2, warning);
    let (status, output, errors) = files.run("xslt --skip-entities --stream text.xsl e.xml");
    assert!((status, output.as_str()) == (0, "aa") && errors.contains(warning), "{errors}");
    let rule = "<assert test='false()'><value-of select=\"string(doc('e.xml'))\"/></assert>";
    std::fs::write(
        files.0.join("e.sch"),
        format!("<schema xmlns='http://purl.oclc.org/dsdl/schematron'><pattern><rule context='/*'>{rule}</rule></pattern></schema>"),
    )
    .unwrap();
    let (status, output, errors) = files.run("validate --skip-entities --schematron e.sch in.xml");
    assert!(status == 1 && output.contains("assert: a (at") && errors == warning, "{output}{errors}");
}

#[test]
fn inclusions() {
    let files = Files::new("xslt-xinclude");
    let include = "<xi:include href='n.xml' xmlns:xi='http://www.w3.org/2001/XInclude'/>";
    std::fs::write(files.0.join("n.xml"), "<n>7</n>").unwrap();
    std::fs::write(files.0.join("i.xml"), format!("<r>{include}</r>")).unwrap();
    let body = format!(
        "<xsl:template match='/'>{{.}}{{doc('i.xml')}}{{document('i.xml')}}<xsl:variable name='v'>{include}</xsl:variable>{{count($v//*:include)}}</xsl:template>"
    );
    std::fs::write(files.0.join("i.xsl"), sheet(&body)).unwrap();
    // The stylesheet itself includes nothing.
    files.gives("xslt --entities . --xinclude i.xsl i.xml", "7771");
    files.gives("xslt --entities . i.xsl i.xml", "1");
}

#[test]
fn choices_of_the_host() {
    let files = Files::new("xslt-choices");
    let raw = "<xsl:output method='html'/><xsl:template match='/'><html><xsl:text disable-output-escaping='yes'>&lt;</xsl:text>\
               {default-language()}</html></xsl:template>";
    std::fs::write(files.0.join("raw.xsl"), sheet(raw)).unwrap();
    let (status, output, errors) = files.run("xslt raw.xsl in.xml");
    assert_eq!(
        (status, output.contains("&lt;en"), errors.contains("has no effect")),
        (0, true, true),
        "{output} {errors}"
    );
    files.gives("xslt --unescaped --html-version 4.01 --language fr-CA raw.xsl in.xml", "<html><fr-CA</html>");
    assert_eq!(files.run("xslt --language ? raw.xsl in.xml").0, 2);
    for wrong in ["x", "0", "6", "NaN"] {
        assert_eq!(files.run(&format!("xslt --html-version {wrong} raw.xsl in.xml")).0, 2, "{wrong}");
    }
    for wrong in ["1p=urn:p", "xmlns=urn:p", "p:q=urn:p", "xml=urn:p"] {
        assert_eq!(files.run(&format!("xslt --namespace {wrong} raw.xsl in.xml")).0, 2, "{wrong}");
    }
    let twice = "<xsl:mode streamable='yes'/><xsl:template match='/'>{count(//a), count(//b)}</xsl:template>";
    std::fs::write(files.0.join("twice.xsl"), sheet(twice)).unwrap();
    assert_eq!(files.run("xslt twice.xsl in.xml").0, 0);
    let (status, _, errors) = files.run("xslt --check-streamability twice.xsl in.xml");
    assert_eq!((status, errors.contains("XTSE3430")), (1, true), "{errors}");
    assert_eq!(files.run("xquery --language de -q default-language()").1, "de");
    assert_eq!(files.run("xpath --language de default-language()").1.trim(), "de");
}

#[test]
fn streaming() {
    let files = Files::new("xslt-stream");
    let write = |name: &str, text: &str| std::fs::write(files.0.join(name), text).unwrap();
    let content = |name: &str| std::fs::read_to_string(files.0.join(name)).unwrap();
    let mode = "<xsl:mode streamable='yes' on-no-match='shallow-copy'/>";
    write("copy.xsl", &sheet(&format!("{mode}<xsl:template match='n'/>")));
    let parts = "<xsl:template match='r'><s><xsl:for-each select='n'><xsl:result-document href='parts/{position()}.xml'><p>{.}</p></xsl:result-document></xsl:for-each></s></xsl:template>";
    write("parts.xsl", &sheet(&format!("{mode}{parts}")));
    write("still.xsl", &sheet("<xsl:template match='/'>{count(//n)}</xsl:template>"));
    write("fails.xsl", &sheet(&format!("{mode}<xsl:template match='n'>{{1 idiv 0}}</xsl:template>")));
    let copy = (0, "<r x=\"y\"/>".to_owned(), String::new());
    assert_eq!(files.run("xslt --stream copy.xsl in.xml"), copy);
    let (status, output, errors) = files.bytes("xslt --stream copy.xsl -", "<r x='y'><n>1</n></r>");
    assert_eq!((status, String::from_utf8(output).unwrap(), errors), copy);
    assert_eq!(files.run("xslt --stream -o new/out.xml copy.xsl in.xml"), (0, String::new(), String::new()));
    assert_eq!(content("new/out.xml"), "<r x=\"y\"/>");
    assert_eq!(files.run("xslt --stream -o new/main.xml parts.xsl in.xml"), (0, String::new(), String::new()));
    assert_eq!((content("new/main.xml").as_str(), content("new/parts/1.xml").as_str()), ("<s/>", "<p>1</p>"));
    // Several parts of the stylesheet need all of the document.
    let fork = "<xsl:template match='/'><xsl:fork><xsl:sequence select='count(r/n)'/><xsl:sequence select='sum(r/n)'/></xsl:fork></xsl:template>";
    write("fork.xsl", &sheet(&format!("{mode}{fork}")));
    let (status, output, errors) = files.bytes("xslt --stream fork.xsl -", "<r><n>1</n><n>6</n></r>");
    assert_eq!((status, String::from_utf8(output).unwrap().as_str(), errors.as_str()), (0, "2 7", ""));
    // Other results need a directory, and cannot leave it.
    let (status, _, errors) = files.run("xslt --stream parts.xsl in.xml");
    assert!(status != 0 && errors.contains("--output"), "{errors}");
    write("leaves.xsl", &sheet(&format!("{mode}{}", parts.replace("parts/{position()}", "../../x"))));
    let (status, _, errors) = files.run("xslt --stream -o new/main.xml leaves.xsl in.xml");
    assert!(status != 0 && errors.contains("not in the directory"), "{errors}");
    assert!(!files.0.join("../x.xml").exists());
    // A stylesheet that needs the whole document gets it.
    for arguments in ["xslt --stream still.xsl in.xml", "xslt --stream --entities . --xinclude copy.xsl in.xml"] {
        let (status, _, errors) = files.run(arguments);
        assert!(status == 0 && errors.contains("read into memory"), "{arguments}: {errors}");
    }
    let (status, _, errors) = files.run("xslt --stream fails.xsl in.xml");
    assert!(status == 1 && errors.contains("FOAR0001"), "{errors}");
    let (status, _, errors) = files.run("xslt --stream copy.xsl none.xml");
    assert!(status == 3 && errors.contains("NMLT0004"), "{errors}");
    // Mistakes in the document have their place, whether it is read in pieces or not.
    write("broken.xml", "<r>\n<n>1</n>\n<n></r>");
    for arguments in ["--stream copy.xsl", "--stream still.xsl", "copy.xsl"] {
        let (status, _, errors) = files.run(&format!("xslt {arguments} broken.xml"));
        assert!(status != 0 && errors.contains("(line 3, column "), "{arguments}: {errors}");
        assert!(errors.trim_end().ends_with("/broken.xml)"), "{arguments}: {errors}");
    }
    // The result must not replace what is being read.
    let (status, _, errors) = files.run("xslt --stream -o in.xml copy.xsl in.xml");
    assert!(status == 1 && errors.contains("XTDE1500"), "{errors}");
    assert_eq!(content("in.xml"), "<r x='y'><n>1</n></r>");
    for arguments in ["--stream --initial-template t main.xsl", "--stream --schema s.xsd copy.xsl in.xml"] {
        assert_eq!(files.run(&format!("xslt {arguments}")).0, 2, "{arguments}");
    }
}

/// Results must not replace each other, whatever the file system takes for the same name.
#[test]
fn results_with_the_same_file() {
    let files = Files::new("xslt-same-file");
    let (status, _, error) = files.run("xslt -o out/a.xml -p to=a.xml many.xsl in.xml");
    assert!(status == 1 && error.contains("XTDE1490"), "{status} {error}");
    if cfg!(windows) {
        let (status, _, error) = files.run("xslt -o out/a.xml -p to=A.XML many.xsl in.xml");
        assert!(status == 1 && error.contains("XTDE1490"), "{status} {error}");
        for name in ["nul", "sub/con.xml", "a.xml.", "a.xml::$DATA", "LPT1.txt/b"] {
            let (status, _, error) = files.run(&format!("xslt -o out/a.xml -p to={name} many.xsl in.xml"));
            assert_eq!(status, 3, "{name}: {error}");
        }
        assert!(!files.0.join("out/a.xml").exists());
        files.gives("xslt -o out/a.xml -p to=console.xml many.xsl in.xml", "");
    }
}

/// Results do not destroy what is being read, whatever name they have for it.
#[test]
fn streams_do_not_write_to_their_source() {
    let files = Files::new("xslt-stream-same-file");
    let mode = "<xsl:mode streamable='yes' on-no-match='shallow-copy'/>";
    std::fs::write(files.0.join("copy.xsl"), sheet(mode)).unwrap();
    let to = "<xsl:param name='to'/><xsl:template match='/'><xsl:result-document href='{$to}'><b/></xsl:result-document><xsl:copy-of select='.'/></xsl:template>";
    std::fs::write(files.0.join("to.xsl"), sheet(&format!("<xsl:mode streamable='yes'/>{to}"))).unwrap();
    let text = format!("<r>{}</r>", "<x>abc</x>".repeat(30_000));
    let source = files.0.join("source.xml");
    let keeps = |name: &str| {
        std::fs::write(&source, &text).unwrap();
        for arguments in [format!("-o {name} copy.xsl"), format!("-o other.xml -p to={name} to.xsl")] {
            let (status, _, error) = files.run(&format!("xslt --stream {arguments} source.xml"));
            assert!(status == 1 && error.contains("XTDE1500"), "{arguments}: {status} {error}");
            assert!(std::fs::read_to_string(&source).unwrap() == text, "{arguments}");
        }
    };
    keeps("source.xml");
    let link = files.0.join("link.xml");
    let _ = std::fs::remove_file(&link);
    std::fs::write(&source, &text).unwrap();
    if std::fs::hard_link(&source, &link).is_ok() {
        keeps("link.xml");
    }
    // A copy with the same times is another file.
    let copy = files.0.join("same.xml");
    std::fs::copy(&source, &copy).unwrap();
    let times = std::fs::metadata(&source).unwrap();
    let times = std::fs::FileTimes::new().set_modified(times.modified().unwrap());
    #[cfg(windows)]
    let times = {
        use std::os::windows::fs::FileTimesExt;
        times.set_created(std::fs::metadata(&source).unwrap().created().unwrap())
    };
    std::fs::File::options().write(true).open(&copy).unwrap().set_times(times).unwrap();
    assert_eq!(files.run("xslt --stream -o same.xml copy.xsl source.xml"), (0, String::new(), String::new()));
    if cfg!(windows) {
        keeps("SOURCE.xml");
        let (status, _, error) = files.run("xslt --stream -o a.xml -p to=A.xml to.xsl source.xml");
        assert!(status == 1 && error.contains("XTDE1490"), "{status} {error}");
    }
    assert_eq!(files.run("xslt --stream -o copy.xml copy.xsl source.xml"), (0, String::new(), String::new()));
    // The document to work on is an input, streamed or not.
    std::fs::write(files.0.join("e.xml"), "<!DOCTYPE r [<!ENTITY e SYSTEM 'e.ent'>]><r>&e;</r>").unwrap();
    for option in ["", "--stream "] {
        let (status, _, error) = files.run(&format!("xslt {option}copy.xsl e.xml"));
        assert!(status == 3 && error.contains("NMLT0002"), "{option}: {status} {error}");
    }
    let (status, _, error) = files.run("xslt --stream copy.xsl none.xml");
    assert!(status == 3 && error.contains("NMLT0004"), "{status} {error}");
}

/// What was ignored without a word, or did something else than expected.
#[test]
fn arguments_that_mean_something() {
    let files = Files::new("xslt-arguments");
    files.gives("xslt -p $a=5 -n p=urn:p -p $p:b=6 main.xsl in.xml", "<o>r56y</o>");
    files.gives("xslt -o - main.xsl in.xml", "<o>r12y</o>");
    assert!(!files.0.join("-").exists());
    let (status, _, error) = files.run("xslt -o - many.xsl in.xml");
    assert!(status == 3 && error.contains("needs the option --output"), "{error}");
    // A schema is checked also if nothing is validated.
    std::fs::write(
        files.0.join("bad.xsd"),
        "<xs:schema xmlns:xs='http://www.w3.org/2001/XMLSchema'><xs:element name='r' type='q'/></xs:schema>",
    )
    .unwrap();
    let (status, _, error) = files.run("xslt -s bad.xsd -t t main.xsl");
    assert!(status == 3 && error.contains("src-resolve"), "{error}");
    files.gives("xslt -s s.xsd -t t main.xsl", "named");
    let warning = "warning: the stylesheet has no parameter Q{urn:p}a\nwarning: the stylesheet has no parameter nope\n";
    let expected = (0, "<o>r12y</o>".to_owned(), warning.to_owned());
    assert_eq!(files.run("xslt -p nope=5 -n q=urn:p -p q:a=1 main.xsl in.xml"), expected);
    files.gives("xslt -p s=7 static.xsl in.xml", "seven");
}

/// Windows has other names for a directory, which are not those in URIs.
#[test]
#[cfg(windows)]
fn results_beside_a_file_with_a_long_path() {
    let files = Files::new("verbatim");
    let directory = files.0.canonicalize().unwrap();
    let directory = directory.display().to_string();
    assert!(directory.starts_with(r"\\?\"), "{directory}");
    let run =
        |href: &str| files.run(&format!(r"xslt --param to={href} --output {directory}\out\a.txt many.xsl in.xml"));
    assert_eq!(run("sub/b.xml"), (0, String::new(), String::new()));
    assert_eq!(std::fs::read_to_string(files.0.join("out/sub/b.xml")).unwrap(), "<b/>");
    assert_eq!(run("a%20b.xml").0, 0);
    assert!(files.0.join("out/a b.xml").exists());
    for href in [
        "../b.xml",
        "file:///C:/b.xml",
        "x%2F..%2F..%2Fb.xml",
        "x%5C..%5C..%5Cb.xml",
        "C%3A/b.xml",
        "sub/nul",
        "b.xml%00",
    ] {
        let (status, _, said) = run(href);
        assert!(status == 3 && said.contains("NMLT0004"), "{href}: {status} {said}");
    }
}
