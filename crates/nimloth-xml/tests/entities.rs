//! External entities, the external DTD subset and parameter entities.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use nimloth_xdm::{Document, Error, NimlothCode, Node, NodeKind, Result};
use nimloth_xml::{FileResolver, ParseOptions, ResourceResolver, parse_str, serialize_node};

/// Entities in memory; everything else stays unread.
#[derive(Default)]
struct Memory {
    files: HashMap<String, Vec<u8>>,
    public_ids: Mutex<Vec<String>>,
    loads: AtomicUsize,
}

impl ResourceResolver for Memory {
    fn load(&self, uri: &str, public_id: Option<&str>) -> Result<Option<Vec<u8>>> {
        self.loads.fetch_add(1, Ordering::Relaxed);
        self.public_ids.lock().unwrap().extend(public_id.map(str::to_owned));
        if uri.contains("forbidden") {
            return Err(Error::nimloth(NimlothCode::Resource, "forbidden"));
        }
        Ok(self.files.get(uri).cloned())
    }
}

const BASE: &str = "http://example.org/doc/main.xml";

fn memory(files: &[(&str, &str)]) -> Arc<Memory> {
    let files = files.iter().map(|(name, text)| (format!("http://example.org/{name}"), text.as_bytes().to_vec()));
    Arc::new(Memory { files: files.collect(), ..Memory::default() })
}

fn options(resolver: Arc<Memory>) -> ParseOptions {
    ParseOptions::default().document_uri(BASE.to_owned()).resolver(Some(resolver))
}

fn parse(text: &str, files: &[(&str, &str)]) -> Result<Document> {
    parse_str(text, &options(memory(files)))
}

/// The document element as XML.
#[track_caller]
fn gives(text: &str, files: &[(&str, &str)], expected: &str) {
    let d = parse(text, files).unwrap_or_else(|e| panic!("{text}: {e}"));
    assert_eq!(serialize_node(&element(&d)), expected, "{text}");
}

#[track_caller]
fn fails(text: &str, files: &[(&str, &str)], code: &str) -> Error {
    match parse(text, files) {
        Ok(d) => panic!("{text} gives {}", serialize_node(&d.root())),
        Err(e) => {
            assert_eq!(e.code().local_name(), code, "{text}: {e}");
            e
        }
    }
}

fn element(d: &Document) -> Node {
    d.root().children().find(|n| n.kind() == NodeKind::Element).unwrap()
}

#[test]
fn general_entities() {
    let files = [
        ("doc/a.xml", "<?xml version='1.0' encoding='UTF-8'?>\n<b>1</b>text<?p d?><b/>"),
        ("doc/b.xml", "<?xml encoding='utf-8'?>&c;-&c;"),
        ("c.xml", "x"),
    ];
    let dtd = "<!DOCTYPE r [<!ENTITY a SYSTEM 'a.xml'><!ENTITY b PUBLIC ' -//X \n Y ' \"b.xml\"><!ENTITY c SYSTEM '/c.xml'>]>";
    gives(&format!("{dtd}<r>&a;</r>"), &files, "<r>\n<b>1</b>text<?p d?><b/></r>");
    gives(&format!("{dtd}<r>&b;&b;</r>"), &files, "<r>x-xx-x</r>");
    // Each is loaded once, with its normalized public identifier.
    let resolver = memory(&files);
    parse_str(&format!("{dtd}<r>&b;&b;</r>"), &options(Arc::clone(&resolver))).unwrap();
    assert_eq!(resolver.loads.load(Ordering::Relaxed), 2);
    assert_eq!(*resolver.public_ids.lock().unwrap(), ["-//X Y"]);
    // Entities that nothing refers to are not loaded.
    let resolver = memory(&[]);
    parse_str(&format!("{dtd}<r/>"), &options(Arc::clone(&resolver))).unwrap();
    assert_eq!(resolver.loads.load(Ordering::Relaxed), 0);
}

#[test]
fn general_entity_errors() {
    let dtd = "<!DOCTYPE r [<!ENTITY a SYSTEM 'a'><!ENTITY i '&a;'><!ENTITY u SYSTEM 'a' NDATA n>]>";
    let content = format!("{dtd}<r>&a;</r>");
    // §4.3.2: the text must be well-formed by itself.
    for text in [
        "<b>",
        "</r><r>",
        "</b>",
        "&a;",
        "&i;",
        "&undeclared;",
        "<!DOCTYPE r>",
        "<![CDATA[",
        "<!--",
        "<p:b/>",
        "\u{1}",
        "<?xml version='1.0'?>",
        "<?xml version='1.0' encoding='utf-8' standalone='yes'?>",
        "<?xml encoding='utf-8' version='1.0'?>",
        " <?xml encoding='utf-8'?>",
    ] {
        fails(&content, &[("doc/a", text)], "NMLT0003");
    }
    // WFC: No External Entity References, also indirectly.
    fails(&format!("{dtd}<r x='&a;'/>"), &[("doc/a", "x")], "NMLT0003");
    fails(&format!("{dtd}<r x='&i;'/>"), &[("doc/a", "x")], "NMLT0003");
    fails(&format!("{dtd}<r>&u;</r>"), &[("doc/a", "x")], "NMLT0003");
    fails(&content, &[], "NMLT0002");
    fails("<!DOCTYPE r [<!ENTITY a SYSTEM 'forbidden'>]><r>&a;</r>", &[], "NMLT0004");
    fails(&content, &[("doc/a", "<?xml encoding='EBCDIC'?>")], "NMLT0002");
    let e = fails(&content, &[("doc/a", "<?xml encoding='utf-8'\n?>\n<b>\n <c x=1/></b>")], "NMLT0003");
    assert!(e.message().contains("in 'http://example.org/doc/a', line 4, column 7"), "{e}");
    assert_eq!(e.location().unwrap().line, 1);
}

#[test]
fn without_a_resolver() {
    let parse = |s: &str| parse_str(s, &ParseOptions::default());
    assert!(parse("<!DOCTYPE r SYSTEM 'x.dtd'><r/>").is_ok());
    let code = |s: &str| parse(s).unwrap_err().code().local_name().to_owned();
    assert_eq!(code("<!DOCTYPE r SYSTEM 'x.dtd'><r>&a;</r>"), "NMLT0002");
    assert_eq!(code("<!DOCTYPE r [<!ENTITY % p SYSTEM 'x'>%p;]><r>&a;</r>"), "NMLT0002");
    assert_eq!(code("<!DOCTYPE r [<!ENTITY a SYSTEM 'x'>]><r>&a;</r>"), "NMLT0002");
    // With standalone='yes' the DTD cannot declare what is used (§4.1).
    assert_eq!(code("<?xml version='1.0' standalone='yes'?><!DOCTYPE r SYSTEM 'x.dtd'><r>&a;</r>"), "NMLT0003");
    // §5.1: what follows an unread parameter entity does not count, since
    // it could contain the first and binding declaration.
    let d = parse("<!DOCTYPE r [<!ATTLIST r a CDATA '1'><!ENTITY % p SYSTEM 'x'>%p;<!ATTLIST r b CDATA '1'>]><r/>");
    assert_eq!(serialize_node(&d.unwrap().root()), "<r a=\"1\"/>");
    assert_eq!(code("<!DOCTYPE r [<!ENTITY % p SYSTEM 'x'>%p;<!ENTITY a 'x'>]><r>&a;</r>"), "NMLT0002");
    let d = parse(
        "<?xml version='1.0' standalone='yes'?><!DOCTYPE r [<!ENTITY % p SYSTEM 'x'>%p;<!ENTITY a 'x'>]><r>&a;</r>",
    );
    assert_eq!(d.unwrap().root().string_value(), "x");
}

#[test]
fn external_subset() {
    let dtd = "<?xml version='1.0' encoding='utf-8'?>
        <!-- c --> <?p?>
        <!ELEMENT r ANY>
        <!ENTITY a 'external'>
        <!ENTITY b 'b'>
        <!ATTLIST r x CDATA 'external' y NMTOKENS ' 1  2 '>";
    let files = [("doc/r.dtd", dtd)];
    gives("<!DOCTYPE r SYSTEM 'r.dtd'><r>&a;&b;</r>", &files, "<r x=\"external\" y=\"1 2\">externalb</r>");
    // The internal subset takes precedence.
    gives(
        "<!DOCTYPE r SYSTEM 'r.dtd' [<!ENTITY a 'internal'><!ATTLIST r x CDATA 'internal'>]><r>&a;&b;</r>",
        &files,
        "<r x=\"internal\" y=\"1 2\">internalb</r>",
    );
    gives("<!DOCTYPE r SYSTEM 'missing'><r/>", &files, "<r/>");
    fails("<!DOCTYPE r SYSTEM 'r.dtd'><r>&c;</r>", &files, "NMLT0002");
    fails("<?xml version='1.0' standalone='yes'?><!DOCTYPE r SYSTEM 'r.dtd'><r>&a;</r>", &files, "NMLT0003");
    for bad in ["<r/>", "text", "]", "<!ENTITY a 'x'", "<!ELEMENT", "&a;", "%a", "]]>", "<!DOCTYPE r>", "<![CDATA[x]]>"]
    {
        fails("<!DOCTYPE r SYSTEM 'r.dtd'><r/>", &[("doc/r.dtd", bad)], "NMLT0003");
    }
    let e = fails("<!DOCTYPE r\nSYSTEM 'r.dtd'><r/>", &[("doc/r.dtd", "\n <!ENTITY>")], "NMLT0003");
    assert!(e.message().contains("doc/r.dtd', line 2"), "{e}");
    assert_eq!(e.location().unwrap().line, 2);
}

#[test]
fn parameter_entities() {
    // XML 1.0 Appendix D, the last example.
    gives(
        "<?xml version='1.0'?>
<!DOCTYPE test [
<!ELEMENT test (#PCDATA) >
<!ENTITY % xx '&#37;zz;'>
<!ENTITY % zz '&#60;!ENTITY tricky \"error-prone\" >' >
%xx;
]>
<test>This sample shows a &tricky; method.</test>",
        &[],
        "<test>This sample shows a error-prone method.</test>",
    );
    // §4.5: references within entity values.
    let e1 = "<!ENTITY % pub    \"&#xc9;ditions Gallimard\" >
<!ENTITY   rights \"All rights reserved\" >
<!ENTITY   book   \"La Peste: Albert Camus,
&#xA9; 1947 %pub;. &rights;\" >";
    gives(
        "<!DOCTYPE r SYSTEM 'b.dtd'><r>&book;</r>",
        &[("doc/b.dtd", e1)],
        "<r>La Peste: Albert Camus,\n\u{a9} 1947 \u{c9}ditions Gallimard. All rights reserved</r>",
    );
    // Within declarations, where they are padded with spaces (§4.4.8), and
    // as names, in lists and in values, where they are not.
    let dtd = "<!ENTITY % name 'r'><!ENTITY % type 'CDATA'><!ENTITY % q \"it's\">
        <!ENTITY % all 'x %type; \"1&#37;\" y CDATA #IMPLIED z (a|b) \"a\"'>
        <!ATTLIST %name; %all;><!ATTLIST %name; w %type; '%q;'><!ENTITY e '[%q;]'>
        <!ELEMENT %name; (#PCDATA|%name;)*>";
    gives("<!DOCTYPE r SYSTEM 'b.dtd'><r>&e;</r>", &[("doc/b.dtd", dtd)], "<r x=\"1%\" z=\"a\" w=\"%q;\">[it's]</r>");
    // External ones, relative to where they are declared.
    let files = [
        ("doc/b.dtd", "<!ENTITY % m SYSTEM '../mod/m.ent'>%m;<!ENTITY a 'too late'>"),
        ("mod/m.ent", "<!ENTITY % n SYSTEM 'n.ent'>%n;<!ENTITY g SYSTEM 'g.xml'>"),
        ("mod/n.ent", "<!ENTITY a 'n'>"),
        ("mod/g.xml", "<g/>"),
    ];
    gives("<!DOCTYPE r SYSTEM 'b.dtd'><r>&a;&g;</r>", &files, "<r>n<g/></r>");
    gives(
        "<!DOCTYPE r [<!ENTITY % m SYSTEM '../mod/m.ent'><!ENTITY a 'first'>%m;]><r>&a;&g;</r>",
        &files,
        "<r>first<g/></r>",
    );
    // The namespaces of names: both kinds can have the same name.
    gives("<!DOCTYPE r [<!ENTITY % a '<!ENTITY a \"1\">'>%a;]><r>&a;</r>", &[], "<r>1</r>");
}

#[test]
fn parameter_entity_errors() {
    // WFC: PEs in Internal Subset.
    fails("<!DOCTYPE r [<!ENTITY % a 'CDATA'><!ATTLIST r x %a; '1'>]><r/>", &[], "NMLT0003");
    fails("<!DOCTYPE r [<!ENTITY % a 'x'><!ENTITY b '%a;'>]><r/>", &[], "NMLT0003");
    fails("<!DOCTYPE r [<!ENTITY b '100%'>]><r/>", &[], "NMLT0003");
    // WFC: No Recursion.
    fails("<!DOCTYPE r [<!ENTITY % a '&#37;a;'>%a;]><r/>", &[], "NMLT0003");
    fails("<!DOCTYPE r [<!ENTITY % a '&#37;b;'><!ENTITY % b '&#37;a;'>%a;]><r/>", &[], "NMLT0003");
    let own = [("doc/r.dtd", "<!ENTITY % a SYSTEM 'r.dtd'>%a;")];
    fails("<!DOCTYPE r SYSTEM 'r.dtd'><r/>", &own, "NMLT0003");
    // WFC: PE Between Declarations.
    for text in ["<!ENTITY a", "'x'>", "]>", "<r/>", "x", "<![INCLUDE[]]>"] {
        let text = text.replace('\'', "\"");
        fails(&format!("<!DOCTYPE r [<!ENTITY % a '{text}'>%a;]><r/>"), &[], "NMLT0003");
    }
    for text in ["% a;", "%;", "%a"] {
        fails(&format!("<!DOCTYPE r [<!ENTITY % a ''>{text}]><r/>"), &[], "NMLT0003");
    }
    // A general entity is none.
    fails("<!DOCTYPE r [<!ENTITY a '<!ENTITY b \"\">'>%a;]><r>&b;</r>", &[], "NMLT0002");
    // The end of a declaration in an entity is only a validity error, as is
    // the start of a conditional section.
    for dtd in [
        "<!ENTITY % a 'ANY>'><!ELEMENT r %a;<!ATTLIST r x CDATA '1'>",
        "<!ENTITY % a ' x CDATA \"1\" > '><!ATTLIST r %a; ",
        "<!ENTITY % a 'INCLUDE['><![ %a; <!ATTLIST r x CDATA '1'> ]]>",
    ] {
        gives("<!DOCTYPE r SYSTEM 'r.dtd'><r/>", &[("doc/r.dtd", dtd)], "<r x=\"1\"/>");
    }
    let files = [("doc/r.dtd", "<!ENTITY % a 'r x'><!ATTLIST %a; CDATA>")];
    fails("<!DOCTYPE r SYSTEM 'r.dtd'><r/>", &files, "NMLT0003");
}

/// A parameter entity may contain the end of markup that starts outside,
/// and the beginning of other markup. Each of these is only a validity error.
#[test]
fn markup_across_parameter_entities() {
    let x = "<!ATTLIST r x CDATA '1'>";
    for dtd in [
        format!("<!ENTITY % a 'ANY><!--c--><?p?> '><!ELEMENT r %a;{x}"),
        "<!ENTITY % a 'ANY> <!ATTLIST r x CDATA \"1\">'><!ELEMENT r %a;".to_owned(),
        // A declaration starts in the entity, with a reference outside.
        "<!ENTITY % b 'CDATA'><!ENTITY % a 'ANY> <!ATTLIST r'><!ELEMENT r %a; x %b; '1'>".to_owned(),
        // Through two entities, and back in the first one.
        "<!ENTITY % b 'ANY> <!ENTITY e \"\">'><!ENTITY % a '&#37;b; <!ATTLIST r x CDATA'><!ELEMENT r %a; '1'>"
            .to_owned(),
        // Entities between declarations there.
        format!("<!ENTITY % b \"{x}\"><!ENTITY % a 'ANY> &#37;b; '><!ELEMENT r %a;"),
        // Conditional sections.
        format!("<!ENTITY % a 'INCLUDE[<!--c-->'><![%a;{x}]]>"),
        format!("<!ENTITY % a 'INCLUDE'><!ENTITY % b 'ANY> <![ &#37;a;'><!ELEMENT r %b; [{x}]]>"),
        format!("<!ENTITY % a 'ANY> <![INCLUDE['><!ELEMENT r %a;{x}]]>"),
        format!("<![INCLUDE[ <!ENTITY % a 'ANY> ]]&gt;'>]]>{x}"),
        format!("<!ENTITY % a 'ANY> ]]>'><![INCLUDE[ <!ELEMENT r %a;{x}"),
        // What is ignored may go across, too.
        format!("<!ENTITY % a 'ANY> <![IGNORE[ <![ '><!ELEMENT r %a;<!ATTLIST r x CDATA '2'>]]> ]]>{x}"),
        format!("<!ENTITY % a 'IGNORE[ <!ATTLIST r x CDATA \"2\"> ]]> <!ELEMENT r ANY>'><![%a;{x}"),
    ] {
        gives("<!DOCTYPE r SYSTEM 'r.dtd'><r/>", &[("doc/r.dtd", &dtd)], "<r x=\"1\"/>");
    }
    for dtd in [
        // Nothing ends what starts in the entity.
        "<!ENTITY % a 'ANY> <!ATTLIST r'><!ELEMENT r %a;",
        "<!ENTITY % a 'ANY> <![INCLUDE['><!ELEMENT r %a;",
        "<!ENTITY % a 'ANY> <![INCLUDE'><!ELEMENT r %a;",
        "<!ENTITY % a 'ANY> <![IGNORE['><!ELEMENT r %a; <![ ]]>",
        // Comments are tokens, which an entity has as a whole (§4.4.8).
        "<!ENTITY % a 'ANY> <!-- '><!ELEMENT r %a; -->",
        "<!ENTITY % a 'ANY> ]]>'><!ELEMENT r %a;",
        "<!ENTITY % a 'ANY> >'><!ELEMENT r %a;",
        "<!ENTITY % a 'ANY> r'><!ELEMENT r %a;",
        "<!ENTITY % a 'OTHER['><![%a;]]>",
        "<!ENTITY % a 'INCLUDE,['><![%a;]]>",
        // WFC: No Recursion.
        "<!ENTITY % a 'ANY> <!ELEMENT b &#37;a;'><!ELEMENT r %a;",
        "<!ENTITY % a 'ANY> &#37;a;'><!ELEMENT r %a;",
        // WFC: PE Between Declarations.
        "<!ENTITY % b '<!ATTLIST r'><!ENTITY % a 'ANY> &#37;b;'><!ELEMENT r %a; >",
    ] {
        fails("<!DOCTYPE r SYSTEM 'r.dtd'><r/>", &[("doc/r.dtd", dtd)], "NMLT0003");
    }
    // System identifiers are relative to the entity where a declaration
    // starts.
    let files = [
        ("doc/r.dtd", "<!ENTITY % a SYSTEM 'sub/a'><!ENTITY e %a; SYSTEM 'f'>"),
        ("doc/sub/a", "SYSTEM 'e'> <!ENTITY f"),
        ("doc/e", "1"),
        ("doc/sub/f", "2"),
    ];
    gives("<!DOCTYPE r SYSTEM 'r.dtd'><r>&e;&f;</r>", &files, "<r>12</r>");
    // With the rest of an unread entity, nothing after it is certain.
    let files = [("doc/r.dtd", "<!ENTITY % a 'ANY> &#37;b;'><!ENTITY % b SYSTEM 'b'><!ELEMENT r %a;<!ENTITY e 'x'>")];
    fails("<!DOCTYPE r SYSTEM 'r.dtd'><r>&e;</r>", &files, "NMLT0002");
}

#[test]
fn unread_parts_never_give_wrong_values() {
    let subset = "<!DOCTYPE r SYSTEM 'r.dtd'>";
    // The value of `a` depends on something unread.
    let files = [("doc/r.dtd", "<!ENTITY % p SYSTEM 'gone'><!ENTITY a 'x%p;y'><!ENTITY b 'b'>")];
    fails(&format!("{subset}<r>&a;</r>"), &files, "NMLT0002");
    fails(&format!("{subset}<r>&b;</r>"), &files, "NMLT0002");
    gives(&format!("{subset}<r/>"), &files, "<r/>");
    let files = [("doc/r.dtd", "<!ENTITY % p SYSTEM 'gone'><!ATTLIST r a %p; b CDATA '1'>")];
    gives(&format!("{subset}<r/>"), &files, "<r/>");
    let files = [("doc/r.dtd", "<!ENTITY % p SYSTEM 'gone'><![%p;[<!ENTITY a 'x'>]]>")];
    fails(&format!("{subset}<r>&a;</r>"), &files, "NMLT0002");
    let files = [("doc/r.dtd", "<!ENTITY % q '%p;'><!ENTITY % p ''>%q;")];
    gives(&format!("{subset}<r/>"), &files, "<r/>");
}

#[test]
fn conditional_sections() {
    let dtd = "<!ENTITY % draft 'INCLUDE'><!ENTITY % final ' IGNORE '>
        <![%draft;[<!ENTITY a 'draft'><![ IGNORE [<!ENTITY b 'no'> ]] ]> <![ junk ]]> ' ]]><!ENTITY b 'yes'>]]>
        <![%final;[<!ENTITY a 'final'>]]>
        <!ENTITY a 'neither'><![INCLUDE[]]><![IGNORE[]]>";
    gives("<!DOCTYPE r SYSTEM 'r.dtd'><r>&a;&b;</r>", &[("doc/r.dtd", dtd)], "<r>draftyes</r>");
    gives(
        "<!DOCTYPE r SYSTEM 'r.dtd' [<!ENTITY % draft 'IGNORE'><!ENTITY % final 'INCLUDE'><!ENTITY b '-'>]><r>&a;&b;</r>",
        &[("doc/r.dtd", dtd)],
        "<r>final-</r>",
    );
    for bad in [
        "<![INCLUDE[",
        "<![IGNORE[ ]]",
        "<![IGNORE[ <![ ]]>",
        "<![OTHER[]]>",
        "<![INCLUDE]]>",
        "<![INCLUDE[]]>]]>",
        "<![INCLUDE[<!ENTITY a 'x']]>",
        "<![[]]>",
    ] {
        fails("<!DOCTYPE r SYSTEM 'r.dtd'><r/>", &[("doc/r.dtd", bad)], "NMLT0003");
    }
    // Not in the internal subset.
    fails("<!DOCTYPE r [<![INCLUDE[]]>]><r/>", &[], "NMLT0003");
}

#[test]
fn base_uris() {
    let files = [
        ("a/a.xml", "<a><i xml:base='s/'/><?p?></a><?q?>&b;&i;<!--c-->"),
        ("a/b/b.xml", "<b xml:base='../x'/>"),
        ("doc/s.xml", "<s/>"),
    ];
    let d = parse(
        "<!DOCTYPE r [<!ENTITY a SYSTEM '../a/a.xml'><!ENTITY b SYSTEM '/a/b/b.xml'><!ENTITY i '<i/>'>]>\
         <r xml:base='http://other.org/'>&a;<n/><?o?>&i;</r>",
        &files,
    )
    .unwrap();
    let r = element(&d);
    let base: Vec<(String, String)> = r
        .axis(nimloth_xdm::node::Axis::Descendant)
        .map(|n| {
            let name = n.name().map_or_else(|| "-".to_owned(), |n| n.local_name().to_owned());
            (name, n.base_uri().unwrap().replace("http://example.org/", ""))
        })
        .collect();
    let expected = [
        ("a", "a/a.xml"),
        ("i", "a/s/"),
        ("p", "a/a.xml"),
        ("q", "a/a.xml"),
        ("b", "a/x"),
        ("i", "a/a.xml"),
        ("-", "http://other.org/"),
        ("n", "http://other.org/"),
        ("o", "http://other.org/"),
        ("i", "http://other.org/"),
    ];
    let expected: Vec<(String, String)> = expected.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect();
    assert_eq!(base, expected);
}

#[test]
fn limits() {
    // Entities count with their full size each time.
    let big = "x".repeat(1 << 20);
    let text = format!("<!DOCTYPE r [<!ENTITY a SYSTEM 'a'>]><r>{}</r>", "&a;".repeat(20));
    fails(&text, &[("doc/a", &big)], "NMLT0001");
    let small = (options(memory(&[("doc/a", &big)]))).max_expanded_bytes(1000);
    let e = parse_str("<!DOCTYPE r SYSTEM 'a'><r/>", &small).unwrap_err();
    assert_eq!(e.code().local_name(), "NMLT0001");
    // Parameter entities that double in size, in values and declarations.
    for (first, reference) in [("x", "'%p{};%p{};'"), ("ANY ", "'%p{}; %p{};'")] {
        let mut dtd = format!("<!ENTITY % p0 '{first}'>");
        for i in 1..60 {
            let value = reference.replace("{}", &(i - 1).to_string());
            dtd.push_str(&format!("<!ENTITY % p{i} {value}>"));
        }
        fails("<!DOCTYPE r SYSTEM 'r.dtd'><r/>", &[("doc/r.dtd", &dtd)], "NMLT0001");
    }
    let mut dtd = String::from("<!ENTITY % p0 ''>");
    for i in 1..60 {
        dtd.push_str(&format!("<!ENTITY % p{i} '&#37;p{0};&#37;p{0};'>", i - 1));
    }
    for depth in [30, 59] {
        let text = format!("<!DOCTYPE r [{dtd}%p{depth};]><r/>");
        assert_eq!(parse_str(&text, &ParseOptions::default()).unwrap_err().code().local_name(), "NMLT0001");
    }
    // Chains of entities.
    let files: Vec<(String, String)> = (0..100).map(|i| (format!("doc/{i}"), format!("<e>&e{};</e>", i + 1))).collect();
    let files: Vec<(&str, &str)> = files.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    let dtd: String = (0..101).map(|i| format!("<!ENTITY e{i} SYSTEM '{i}'>")).collect();
    fails(&format!("<!DOCTYPE r [{dtd}]><r>&e0;</r>"), &files, "NMLT0001");
}

#[test]
#[cfg_attr(target_family = "wasm", ignore = "needs paths of the host")]
fn files() {
    let directory = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("entities");
    let inner = directory.join("inner space");
    std::fs::create_dir_all(inner.join("sub")).unwrap();
    std::fs::write(directory.join("secret.txt"), "secret").unwrap();
    std::fs::write(inner.join("sub/e.xml"), "<e/>").unwrap();
    std::fs::write(inner.join("d.dtd"), "<!ENTITY e SYSTEM 'sub/e.xml'>").unwrap();
    let uri = nimloth_xdm::uri::file_path_to_uri(&inner.join("main.xml").display().to_string());
    let resolver: Arc<dyn ResourceResolver> = Arc::new(FileResolver::new(&inner).unwrap());
    let options = ParseOptions::default().document_uri(uri).resolver(Some(resolver));
    let d = parse_str("<!DOCTYPE r SYSTEM 'd.dtd'><r>&e;</r>", &options).unwrap();
    assert_eq!(serialize_node(&d.root()), "<r><e/></r>");
    let entity = |id: &str| {
        parse_str(&format!("<!DOCTYPE r [<!ENTITY e SYSTEM '{id}'>]><r>&e;</r>"), &options)
            .unwrap_err()
            .message()
            .replace(id, "")
            .rsplit("': ")
            .next()
            .unwrap()
            .to_owned()
    };
    // Existing and missing files outside cannot be told apart.
    let refused = "there is no such file in the permitted directory";
    for outside in
        ["../secret.txt", "../missing", "sub/../../secret.txt", "%2E%2E/secret.txt", "..%5Csecret.txt", "sub"]
    {
        assert_eq!(entity(outside), refused, "{outside}");
    }
    let absolute = nimloth_xdm::uri::file_path_to_uri(&directory.join("secret.txt").display().to_string());
    assert_eq!(entity(&absolute), refused);
    assert_eq!(entity("file://server/share/x"), refused);
    // Other schemes stay unread.
    let remote = "<!DOCTYPE r [<!ENTITY e SYSTEM 'http://example.org/'>]><r>&e;</r>";
    assert_eq!(parse_str(remote, &options).unwrap_err().code().local_name(), "NMLT0002");
    let small = FileResolver::new(&inner).unwrap().max_bytes(3);
    let small = options.clone().resolver(Some(Arc::new(small)));
    let e = parse_str("<!DOCTYPE r [<!ENTITY e SYSTEM 'sub/e.xml'>]><r>&e;</r>", &small).unwrap_err();
    assert_eq!(e.code().local_name(), "NMLT0001");
    assert_eq!(FileResolver::new(directory.join("none")).unwrap_err().code().local_name(), "NMLT0004");
    assert_eq!(FileResolver::new(directory.join("secret.txt")).unwrap_err().code().local_name(), "NMLT0004");
}

#[test]
fn undeclared_entities() {
    // WFC: Entity Declared applies only without external subset and
    // parameter-entity references, or with standalone='yes'.
    fails("<r>&e;</r>", &[], "NMLT0003");
    fails("<!DOCTYPE r []><r>&e;</r>", &[], "NMLT0003");
    let dtd = "<!DOCTYPE r [<!ENTITY % p ''>%p;]><r>&e;</r>";
    fails(dtd, &[], "NMLT0002");
    fails(&format!("<?xml version='1.0' standalone='yes'?>{dtd}"), &[], "NMLT0003");
}

#[test]
fn element_and_notation_declarations() {
    let dtd = |declaration: &str| format!("<!DOCTYPE r [{declaration}]><r/>");
    for good in [
        "<!ELEMENT r EMPTY>",
        "<!ELEMENT r ANY >",
        "<!ELEMENT r (#PCDATA)>",
        "<!ELEMENT r ( #PCDATA )*>",
        "<!ELEMENT r (#PCDATA|a | b:c)*>",
        "<!ELEMENT r (a)>",
        "<!ELEMENT r ((a?,b+)|c*|(d|e)*)+ >",
        "<!NOTATION n SYSTEM 'a'>",
        "<!NOTATION n PUBLIC 'a'>",
        "<!NOTATION n PUBLIC 'a' >",
        "<!NOTATION n PUBLIC \"a'b\" '<>' >",
        "<!ATTLIST r a NOTATION (n | m) #IMPLIED>",
    ] {
        gives(&dtd(good), &[], "<r/>");
    }
    for bad in [
        "<!ELEMENT r>",
        "<!ELEMENT r empty>",
        "<!ELEMENT r EMPTYx>",
        "<!ELEMENT r a>",
        "<!ELEMENT (r|s) ANY>",
        "<!ELEMENT r - o EMPTY>",
        "<!ELEMENT r ()>",
        "<!ELEMENT r (a,)>",
        "<!ELEMENT r (a b)>",
        "<!ELEMENT r (a,b|c)>",
        "<!ELEMENT r (a|b,c)>",
        "<!ELEMENT r (a ?)>",
        "<!ELEMENT r (a) +>",
        "<!ELEMENT r (a)??>",
        "<!ELEMENT r ((a)>",
        "<!ELEMENT r (a))>",
        "<!ELEMENT r (#PCDATA|a)>",
        "<!ELEMENT r (#PCDATA,a)*>",
        "<!ELEMENT r (#PCDATA|(a))*>",
        "<!ELEMENT r (#PCDATA|a*)*>",
        "<!ELEMENT r (#PCDATA)+>",
        "<!ELEMENT r (a|#PCDATA)*>",
        "<!ELEMENT r (a)--c-->",
        "<!NOTATION n>",
        "<!NOTATION n 'a'>",
        "<!NOTATION n SYSTEM>",
        "<!NOTATION n PUBLIC '{'>",
        "<!NOTATION n PUBLIC 'a''b'>",
        "<!NOTATION a:n SYSTEM 'a'>",
        "<!ATTLIST r a NOTATION (n|0) #IMPLIED>",
        "<!ENTITY e SYSTEM 'a' NDATA a:n>",
    ] {
        fails(&dtd(bad), &[], "NMLT0003");
    }
    // Also where declarations do not count any more.
    fails(&dtd("<!ENTITY % p SYSTEM 'gone'>%p;<!ENTITY e>"), &[], "NMLT0003");
    // Deep models need no stack.
    let model = format!("<!ELEMENT r {}a{}>", "(".repeat(200_000), ")".repeat(200_000));
    gives(&dtd(&model), &[], "<r/>");
}

#[test]
fn versions_of_entities() {
    let parse = |document: &str, entity: &str| {
        let memory =
            Memory { files: HashMap::from([("urn:e".to_owned(), entity.as_bytes().to_vec())]), ..Memory::default() };
        let options = ParseOptions::default().resolver(Some(Arc::new(memory)));
        let text = format!("<?xml version='{document}'?><!DOCTYPE a [<!ENTITY e SYSTEM 'urn:e'>]><a>&e;</a>");
        parse_str(&text, &options).map(|d| d.root().string_value())
    };
    let labelled = |version: &str, text: &str| format!("<?xml version='{version}' encoding='UTF-8'?>{text}");
    // The rules of the document count for its entities.
    assert_eq!(parse("1.1", "&#1;\u{85}").unwrap(), "\u{1}\n");
    assert_eq!(parse("1.1", &labelled("1.0", "&#1;\u{85}")).unwrap(), "\u{1}\n");
    assert_eq!(parse("1.1", &labelled("1.1", "&#1;")).unwrap(), "\u{1}");
    assert_eq!(parse("1.0", "\u{85}").unwrap(), "\u{85}");
    assert_eq!(parse("1.1", "\u{1}").unwrap_err().code().local_name(), "NMLT0003");
    // An entity cannot have a later version than the document.
    assert_eq!(parse("1.0", &labelled("1.1", "x")).unwrap_err().code().local_name(), "NMLT0003");
}

fn skipping(text: &str, files: &[(&str, &str)]) -> Result<Document> {
    parse_str(text, &options(memory(files)).skip_unknown_entities(true))
}

#[track_caller]
fn skips(text: &str, files: &[(&str, &str)], expected: &str, names: &[&str]) {
    assert_eq!(parse(text, files).map(|_| ()).unwrap_err().code().local_name(), "NMLT0002", "{text}");
    let d = skipping(text, files).unwrap_or_else(|e| panic!("{text}: {e}"));
    assert_eq!(serialize_node(&element(&d)), expected, "{text}");
    assert_eq!(d.skipped_entities().collect::<Vec<_>>(), names, "{text}");
}

#[test]
fn unknown_entities_can_be_left_out() {
    // Not declared, where a declaration may be missing.
    skips("<!DOCTYPE r SYSTEM 'x.dtd'><r>a&b;c<b/>&a;</r>", &[], "<r>ac<b/></r>", &["a", "b"]);
    // External, but not loaded.
    skips("<!DOCTYPE r [<!ENTITY a SYSTEM 'x'>]><r>&a;-&a;</r>", &[], "<r>-</r>", &["a"]);
    // Everything was read, and there is no declaration.
    let files = [("doc/r.dtd", "<!ELEMENT r ANY>")];
    skips("<!DOCTYPE r SYSTEM 'r.dtd'><r x='1&a;2'>&b;</r>", &files, "<r x=\"12\"/>", &["a", "b"]);
    // In the text of other entities.
    let subset = "<!DOCTYPE r [<!ENTITY % p SYSTEM 'x'><!ENTITY a '(&b;)'>%p;]>";
    skips(&format!("{subset}<r>&a;</r>"), &[], "<r>()</r>", &["b"]);
}

#[test]
fn errors_that_unknown_entities_do_not_hide() {
    let code = |text: &str| skipping(text, &[]).map(|_| ()).unwrap_err().code().local_name().to_owned();
    // A declaration is required here (WFC: Entity Declared).
    assert_eq!(code("<r>&a;</r>"), "NMLT0003");
    assert_eq!(code("<!DOCTYPE r [<!ELEMENT r ANY>]><r>&a;</r>"), "NMLT0003");
    assert_eq!(code("<?xml version='1.0' standalone='yes'?><!DOCTYPE r SYSTEM 'x'><r>&a;</r>"), "NMLT0003");
    // External entities have no place in attributes.
    assert_eq!(code("<!DOCTYPE r [<!ENTITY a SYSTEM 'x'>]><r x='&a;'/>"), "NMLT0003");
    assert_eq!(code("<!DOCTYPE r SYSTEM 'x'><r>&a</r>"), "NMLT0003");
    // What the resolver refuses is no unknown entity.
    assert_eq!(code("<!DOCTYPE r [<!ENTITY a SYSTEM 'forbidden'>]><r>&a;</r>"), "NMLT0004");
    // They count as expansions.
    let options = ParseOptions::default().max_entity_expansions(2).skip_unknown_entities(true);
    let e = parse_str("<!DOCTYPE r SYSTEM 'x'><r>&a;&a;&a;</r>", &options).map(|_| ()).unwrap_err();
    assert_eq!(e.category(), nimloth_xdm::ErrorCategory::Limit);
}

#[test]
fn validation_does_not_leave_entities_out() {
    let options = (options(memory(&[]))).skip_unknown_entities(true);
    let e = nimloth_xml::validate_document("<!DOCTYPE r SYSTEM 'x.dtd'><r>&a;</r>".as_bytes(), &options, 10);
    assert_eq!(e.map(|_| ()).unwrap_err().code().local_name(), "NMLT0002");
}

/// XDM 3.1 §6.7.3: no text nodes for white space in element content, if asked for.
#[test]
fn white_space_in_element_content() {
    let dtd = "<!ELEMENT a (b|c)*><!ELEMENT b (#PCDATA|c)*><!ELEMENT c EMPTY><!ENTITY s ' '><!ENTITY t ' t'>";
    let skips = |content: &str, expected: &str| {
        let text = format!("<!DOCTYPE a [{dtd}]><a>{content}</a>");
        let options = ParseOptions::default().skip_element_whitespace(true);
        let document = parse_str(&text, &options).unwrap_or_else(|e| panic!("{e}: {content}"));
        assert_eq!(serialize_node(&document.root()), format!("<a>{expected}</a>"), "{content}");
        // By default everything stays.
        let all = parse_str(&text, &ParseOptions::default()).unwrap();
        let kept = content.replace("&s;", " ").replace("&t;", " t").replace("&#32;", " ");
        let kept = kept.replace("<![CDATA[ ]]>", " ").replace("<c></c>", "<c/>");
        assert_eq!(serialize_node(&all.root()), format!("<a>{kept}</a>"), "{content}");
    };
    skips(" <b> </b>\n\t<c/> ", "<b> </b><c/>");
    skips(" <!--x--> <?y z?> ", "<!--x--><?y z?>");
    skips(" &s; <c/>&s;", "<c/>");
    // Elements that the DTD does not know, or that have mixed content.
    skips("<d> <c/> </d> <b> <c/> </b>", "<d> <c/> </d><b> <c/> </b>");
    // Only whole text nodes are left out. This is not valid, but well-formed.
    skips(" x <c/> ", " x <c/>");
    skips(" &t; <c/>", "  t <c/>");
    skips(" <![CDATA[ ]]> <c/> ", "   <c/>");
    skips(" &#32; <c/> ", "   <c/>");
    skips("&#32;&s; <c/> <c/>", "   <c/><c/>");
    // The first declaration counts, also one in an external subset.
    for (subset, expected) in
        [("<!ELEMENT a (c)><!ELEMENT a ANY>", "<a><c/></a>"), ("<!ELEMENT a ANY><!ELEMENT a (c)>", "<a> <c/> </a>")]
    {
        let options = (options(memory(&[("d", subset)]))).skip_element_whitespace(true);
        let document = parse_str("<!DOCTYPE a SYSTEM '../d'><a> <c/> </a>", &options).unwrap();
        assert_eq!(serialize_node(&document.root()), expected, "{subset}");
    }
}

/// §4.1: in standalone documents, one declaration has to be outside of parameter entities. It need not be the first.
#[test]
fn several_declarations_in_standalone_documents() {
    let declared = "<!ENTITY % p \"<!ENTITY e 'x'>\">";
    let text = |standalone: &str, dtd: &str| {
        format!("<?xml version='1.0' standalone='{standalone}'?><!DOCTYPE a [{declared}{dtd}]><a>&e;</a>")
    };
    let value = |text: &str| {
        let parsed = nimloth_xml::parse_str(text, &nimloth_xml::ParseOptions::default());
        parsed.map(|document| document.root().string_value()).map_err(|error| error.code().to_string())
    };
    for dtd in ["%p;<!ENTITY e 'y'>", "%p;%p;<!ENTITY e 'y'>", "%p;<!ENTITY e 'y'>%p;", "%p;<!ENTITY e SYSTEM 'none'>"]
    {
        assert_eq!(value(&text("yes", dtd)).as_deref(), Ok("x"), "{dtd}");
        assert_eq!(value(&text("no", dtd)).as_deref(), Ok("x"), "{dtd}");
    }
    assert_eq!(value(&text("yes", "<!ENTITY e 'y'>%p;")).as_deref(), Ok("y"));
    assert!(value(&text("yes", "%p;")).is_err());
    assert_eq!(value(&text("no", "%p;")).as_deref(), Ok("x"));
}

/// §5.1: declarations after a parameter entity that is not read do not count, but have to be well-formed.
#[test]
fn defaults_that_do_not_count() {
    let text = |rest: &str| format!("<!DOCTYPE a [<!ENTITY % p SYSTEM 'none'> %p; <!ENTITY e 'v'> {rest}]><a/>");
    let parse = |rest: &str| parse_str(&text(rest), &ParseOptions::default());
    for rest in [
        "<!ATTLIST a b CDATA '&e;'>",
        "<!ATTLIST a b CDATA #FIXED '&none;' c CDATA 'x&#65;&lt;'>",
        "<!ATTLIST a b (x|y) 'z&e;'>",
    ] {
        let document = parse(rest).unwrap_or_else(|e| panic!("{rest}: {e}"));
        assert_eq!(serialize_node(&element(&document)), "<a/>", "{rest}");
    }
    for rest in [
        "<!ATTLIST a b CDATA '<'>",
        "<!ATTLIST a b CDATA '&'>",
        "<!ATTLIST a b CDATA '&;'>",
        "<!ATTLIST a b CDATA '&e'>",
        "<!ATTLIST a b CDATA '&#x0;'>",
        "<!ATTLIST a b CDATA '&#;'>",
        "<!ATTLIST a b CDATA 'x>",
        "<!ATTLIST a b CDATA x>",
    ] {
        assert!(parse(rest).is_err(), "{rest}");
    }
    // Where they count, entities have to be declared.
    assert!(parse_str("<!DOCTYPE a [<!ATTLIST a b CDATA '&none;'>]><a/>", &ParseOptions::default()).is_err());
    gives("<!DOCTYPE a [<!ENTITY e 'v'><!ATTLIST a b CDATA '&e;'>]><a/>", &[], "<a b=\"v\"/>");
}
