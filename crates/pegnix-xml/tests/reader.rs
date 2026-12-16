//! Reading documents in pieces gives what parsing them as a whole gives.
#![allow(clippy::unwrap_used, clippy::panic)]

use std::collections::HashMap;
use std::io::Read;
use std::sync::Arc;

use pegnix_xdm::node::Axis;
use pegnix_xdm::{Error, Node, NodeSource, StreamedDocument};
use pegnix_xml::{DocumentReader, ParseOptions, ResourceResolver, parse_document, serialize_node};

/// Gives a few bytes at a time.
struct Slow(Vec<u8>, usize, usize);

impl Read for Slow {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let rest = self.0.get(self.1..).unwrap_or_default();
        let count = rest.len().min(self.2).min(buffer.len());
        buffer[..count].copy_from_slice(&rest[..count]);
        self.1 += count;
        Ok(count)
    }
}

struct Texts(HashMap<&'static str, &'static str>);

impl ResourceResolver for Texts {
    fn load(&self, uri: &str, _: Option<&str>) -> pegnix_xdm::Result<Option<Vec<u8>>> {
        Ok(self.0.get(uri).map(|t| t.as_bytes().to_vec()))
    }
}

fn options() -> ParseOptions {
    let texts = HashMap::from([
        ("http://x/e.ent", "<?xml encoding='UTF-8'?>\n<e xml:base='sub/'>from outside<?pi there?></e>tail"),
        ("http://x/d.dtd", "<!ATTLIST b later CDATA 'default'><!ENTITY more '<b>&lt;</b>'>"),
    ]);
    ParseOptions {
        document_uri: Some("http://x/doc.xml".to_owned()),
        resolver: Some(Arc::new(Texts(texts))),
        line_numbers: true,
        ..ParseOptions::default()
    }
}

/// All that can be seen of a tree.
fn describe(root: &Node) -> String {
    let mut out = serialize_node(root);
    for node in root.axis(Axis::DescendantOrSelf) {
        out.push_str(&format!("\n{:?} {:?} {:?}", node.kind(), node.line(), node.base_uri()));
        for attribute in node.attributes() {
            out.push_str(&format!(" {} {} {}", attribute.is_id(), attribute.is_idrefs(), attribute.string_value()));
        }
    }
    let document = root.document();
    out.push_str(&format!("\n{:?} {:?}", document.document_uri(), document.unparsed_entities().collect::<Vec<_>>()));
    out
}

type Outcome = Result<String, (String, String, Option<pegnix_xdm::Location>)>;

fn outcome(result: Result<String, Error>) -> Outcome {
    result.map_err(|e| (e.code().lexical(), e.message().to_owned(), e.location()))
}

fn whole(bytes: &[u8]) -> Outcome {
    outcome(parse_document(bytes, &options()).map(|d| describe(&d.root())))
}

/// `at_once` reads everything when it is asked for, otherwise nodes are read one
/// by one.
fn pieces(bytes: &[u8], size: usize, at_once: bool) -> Outcome {
    let read = || {
        let reader = DocumentReader::new(Box::new(Slow(bytes.to_vec(), 0, size)), &options())?;
        let document = StreamedDocument::open(Box::new(reader), Some("http://x/doc.xml"), None)?;
        if at_once {
            document.root().keep();
            document.check()?;
            return Ok(describe(document.root()));
        }
        // Nothing is kept, but errors must be the same.
        let mut open = vec![document.root().read_children()];
        let mut text = String::new();
        while let Some(children) = open.last_mut() {
            match children.next(&mut |_, _| Ok(()))? {
                Some(node) if node.is_unread() => open.push(node.read_children()),
                Some(node) if node.kind() == pegnix_xdm::NodeKind::Text => text.push_str(&node.string_value()),
                Some(_) => {}
                None => {
                    open.pop();
                }
            }
        }
        assert_eq!(document.kept(), 0);
        Ok(text)
    };
    outcome(read())
}

/// What a source still has, and how it ends.
fn rest(source: &mut dyn NodeSource) -> Vec<String> {
    let mut out = Vec::new();
    loop {
        match source.next_event() {
            Ok(Some(event)) => out.push(format!("{event:?}")),
            Ok(None) => return out,
            Err(e) => {
                out.push(format!("{e:?}"));
                return out;
            }
        }
    }
}

/// From every place of the document, reading it again gives the same.
fn check_resuming(bytes: &[u8], size: usize) {
    let shared: Arc<[u8]> = Arc::from(bytes);
    let again = move |from| Ok(Box::new(Slow(shared.to_vec(), from as usize, size)) as Box<dyn Read + Send>);
    let Ok(input) = again(0) else { return };
    let Ok(reader) = DocumentReader::new(input, &options()) else { return };
    let mut reader = reader.reopening(Arc::new(again));
    let mut places = Vec::new();
    let mut events = Vec::new();
    let step = 1 + bytes.len() / 60;
    loop {
        if events.len() % step == 0 {
            places.extend(reader.checkpoint().map(|place| (events.len(), place)));
        }
        match reader.next_event() {
            Ok(Some(event)) => events.push(format!("{event:?}")),
            Ok(None) => break,
            Err(e) => {
                events.push(format!("{e:?}"));
                break;
            }
        }
    }
    for (number, place) in &places {
        // More than once.
        for _ in 0..2 {
            let mut resumed = place.resume().unwrap();
            assert_eq!(rest(&mut *resumed), events[*number..], "{number}");
        }
    }
}

fn check(bytes: &[u8]) {
    for size in [1, 1000] {
        if size == 1000 || bytes.len() < 10_000 {
            check_resuming(bytes, size);
        }
    }
    let expected = whole(bytes);
    let label = String::from_utf8_lossy(&bytes[..bytes.len().min(300)]).into_owned();
    for size in [1, 7, 1000, 1 << 20] {
        if size < 1000 && bytes.len() > 10_000 {
            continue;
        }
        assert_eq!(pieces(bytes, size, true), expected, "{label}");
        let one_by_one = pieces(bytes, size, false);
        match &expected {
            Ok(_) => {
                let document = parse_document(bytes, &options()).unwrap();
                assert_eq!(one_by_one.unwrap(), document.root().string_value(), "{label}");
            }
            Err(e) => assert_eq!(&one_by_one.unwrap_err(), e, "{label}"),
        }
    }
}

const DOCUMENTS: &[&str] = &[
    "<a/>",
    "<?xml version='1.0' standalone='yes'?>\r\n<!--c--><?p d?>\n<a x='1'>t</a>\n<!--e-->\n<?q?>\n",
    "<a xmlns='u' xmlns:p='v'><p:b p:c='&lt;&#65;&amp;'/><b xmlns=''>x<![CDATA[<]]]]>y</b>]] ></a>",
    "<!DOCTYPE a [<!-- ' ]> --><?pi ]> ?><!ENTITY e 'a]>\"b'><!ENTITY f \"<b>&e;</b>\"><!ELEMENT a ANY>\n\
     <!ATTLIST b i ID #IMPLIED r IDREFS 'x y'>]>\n<a>1&e;2&f;<b i=' k '/></a>",
    "<!DOCTYPE a SYSTEM 'd.dtd' [<!ENTITY x SYSTEM 'e.ent'><!NOTATION n SYSTEM 'n'>\
     <!ENTITY u SYSTEM 'pic' NDATA n>]><a>\n<b>&x;</b>&more;\n\n<c/></a>",
    "<?xml version='1.1'?><a>\u{85}\u{2028}&#1;</a>",
    "<a xml:id=' i ' xml:base='q/'><b xml:base='r'/><?pi?></a>",
];

const MALFORMED: &[&str] = &[
    "",
    "  ",
    "<",
    "<a",
    "<a>",
    "<a><b></a>",
    "<a>x</a>y",
    "<a/><b/>",
    "text",
    "<!-- -- --><a/>",
    "<a>\n<!-- -- --></a>",
    "<a>\n ]]> </a>",
    "<a>]]",
    "<a>&b;</a>",
    "<a>&b</a>",
    "<a>& b</a>",
    "<a><![CDATA[x</a>",
    "<a><![CDAT[x]]></a>",
    "<a x='1' x='2'/>",
    "<a x='<'/>",
    "<a x=1/>",
    "<a><b x='1'y='2'/></a>",
    "<a><?xml ?></a>",
    "<!DOCTYPE a [<!ENTITY e 'x'><a/>",
    "<!DOCTYPE a",
    "<!DOCTYP a><a/>",
    "<a/><!DOCTYPE a>",
    "<!DOCTYPE a [<!ENTITY e '<b>'>]><a>\n&e;</a>",
    "<?xml version='1.0'",
    "<a>\n\n  <b:c/></a>",
    "<a/><!-- x",
];

#[test]
fn same_result() {
    for text in DOCUMENTS.iter().chain(MALFORMED) {
        check(text.as_bytes());
    }
}

/// With so much before and after it that it is at the border of two pieces.
#[test]
fn at_the_border_of_pieces() {
    let items = [
        "<b x='>' y=\">'\"/>",
        "<!-- - > -->",
        "<![CDATA[]]]]>",
        "&#x1F600;",
        "\u{1F600}]]\r\n",
        "<?p <a> ?>",
        "<b>\r</b>",
        "&e;",
        "]]>",
        "&nothing;",
    ];
    for item in items {
        for before in 0..item.len().min(12) {
            let fill = "x".repeat(65_536 - 46 - before);
            let text = format!("<!DOCTYPE a [<!ENTITY e '<c>&#60;d/></c>'>]>\n<a>{fill}{item}<d/>{item}\n</a>");
            let bytes = text.as_bytes();
            assert_eq!(pieces(bytes, 1 << 20, true), whole(bytes), "{item} {before}");
        }
    }
}

#[test]
fn long_items() {
    let long = "lorem ipsum \n".repeat(40_000);
    check(format!("<a><!--{long}--><b x='{long}'/><![CDATA[{long}]]>{long}<?p {long}?>{long}</a>").as_bytes());
    check(format!("<!DOCTYPE a [<!--{long}-->]><a/><!--{long}-->").as_bytes());
    let mut utf16 = vec![0xFE, 0xFF];
    utf16.extend(format!("<a>{long}\u{1F600}</a>").encode_utf16().flat_map(u16::to_be_bytes));
    check(&utf16);
    check(&[b"<?xml version='1.0' encoding='ISO-8859-1'?><a>\xE4", long.as_bytes(), b"\xFC</a>"].concat());
}

#[test]
fn limits() {
    let deep = "<a>".repeat(100_000);
    let open = |options: &ParseOptions, bytes: &[u8]| {
        let reader = DocumentReader::new(Box::new(Slow(bytes.to_vec(), 0, 5000)), options).unwrap();
        let document = StreamedDocument::open(Box::new(reader), None, None)?;
        document.root().keep();
        document.check()
    };
    assert_eq!(open(&options(), deep.as_bytes()).unwrap_err().code().local_name(), "PGNX0001");
    let few = ParseOptions { max_steps: 1000, ..options() };
    let text = format!("<a>{}</a>", "<b/>".repeat(5000));
    assert_eq!(open(&few, text.as_bytes()).unwrap_err().code().local_name(), "XPDY0130");
    open(&options(), text.as_bytes()).unwrap();
    let include = ParseOptions { xinclude: true, ..options() };
    let error = DocumentReader::new(Box::new(Slow(Vec::new(), 0, 1)), &include).unwrap_err();
    assert_eq!(error.code().local_name(), "PGNX0002");
}

/// The input fails in the middle.
#[test]
fn errors_of_the_input() {
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("the line is dead"))
        }
    }
    let text = format!("<a>{}", "<b/>".repeat(80_000));
    let input = std::io::Cursor::new(text.into_bytes()).chain(Broken);
    let reader = DocumentReader::new(Box::new(input), &options()).unwrap();
    let document = StreamedDocument::open(Box::new(reader), None, None).unwrap();
    let a = document.root().read_children().next(&mut |_, _| Ok(())).unwrap().unwrap();
    let mut children = a.read_children();
    let error = loop {
        match children.next(&mut |_, _| Ok(())) {
            Ok(node) => drop(node.unwrap()),
            Err(e) => break e,
        }
    };
    assert_eq!(error.code().lexical(), "err:FODC0002");
    assert!(error.message().contains("the line is dead"));
}

#[test]
fn reading_again() {
    // Not without a way to open it, and not if all of it is in memory anyway.
    let reader = DocumentReader::new(Box::new(Slow(b"<a/>".to_vec(), 0, 9)), &options()).unwrap();
    assert!(reader.checkpoint().is_none());
    let encoded = b"<?xml version='1.0' encoding='Shift_JIS'?><a/>".to_vec();
    let reader = DocumentReader::new(Box::new(Slow(encoded, 0, 9)), &options()).unwrap();
    let reader = reader.reopening(Arc::new(|_| Err(std::io::Error::other("gone"))));
    assert!(reader.checkpoint().is_none());
    let reader = DocumentReader::new(Box::new(Slow(b"<a/>".to_vec(), 0, 9)), &options()).unwrap();
    let reader = reader.reopening(Arc::new(|_| Err(std::io::Error::other("gone"))));
    let error = reader.checkpoint().unwrap().resume().err().unwrap();
    assert!(error.is("FODC0002") && error.message().contains("gone"), "{error}");
}
