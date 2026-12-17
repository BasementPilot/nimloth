// The tests of the JavaScript API. They need nothing but the language, so
// that they run in Node.js, Deno, Bun and browsers.

import * as api from "../js/pegnix.js";
import { Program } from "../js/wasi.js";
import { decode, encode } from "../js/wire.js";

const { Atomic, Node, Pegnix, PegnixError, XdmArray, XdmFunction } = api;

const XSL = (body, attributes = "") =>
  `<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform" ${attributes}>${body}</xsl:stylesheet>`;
const XSD = (body, attributes = "") =>
  `<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" ${attributes}>${body}</xs:schema>`;

/** Values as text that shows their types. */
function show(value) {
  if (Array.isArray(value)) return `(${value.map(show).join(", ")})`;
  if (value instanceof Node) return `${value.kind} ${value}`;
  if (value instanceof Atomic) return `${value.type}:${value.value}`;
  if (value instanceof XdmArray) return `[${value.members.map(show).join(", ")}]`;
  if (value instanceof XdmFunction) return `${value.name}#${value.arity}`;
  if (value instanceof Map) return `{${[...value].map(([k, v]) => `${show(k)}: ${show(v)}`).join(", ")}}`;
  if (value instanceof Uint8Array) return `bytes ${[...value].join(" ")}`;
  if (typeof value === "bigint") return `${value}n`;
  if (Object.is(value, -0)) return "-0";
  if (typeof value === "string") return JSON.stringify(value);
  if (value !== null && typeof value === "object") {
    return `{${Object.keys(value).map((k) => `${k}=${show(value[k])}`).join(" ")}}`;
  }
  return String(value);
}

function equal(actual, expected) {
  const [a, e] = [show(actual), show(expected)];
  if (a !== e) throw new Error(`expected ${e}\n     got ${a}`);
}

function fails(code, work) {
  let error;
  try {
    work();
  } catch (e) {
    error = e;
  }
  if (error === undefined) throw new Error(`expected the error ${code}, but there was none`);
  if (!(error instanceof PegnixError)) throw error;
  equal(error.code, code);
  return error;
}

export const tests = {
  "the module says what it is"({ pegnix }) {
    equal(/^\d+\.\d+\.\d+$/.test(pegnix.version), true);
    equal(/^\d+\.0\.0$/.test(pegnix.unicodeVersion), true);
  },

  "documents and nodes"({ pegnix }) {
    const doc = pegnix.parse(`<p:a xmlns:p="urn:p" x="1" p:y="2">t<b/>\n<?i c?><!--d--></p:a>`, { uri: "urn:doc" });
    equal([doc.kind, doc.name, doc.documentUri, doc.baseUri, doc.line], ["document-node", null, "urn:doc", "urn:doc", null]);
    const [a] = doc.children;
    equal([a.kind, a.name, a.localName, a.namespace, a.prefix], ["element", "p:a", "a", "urn:p", "p"]);
    equal(a.children.map((node) => node.kind), ["text", "element", "text", "processing-instruction", "comment"]);
    equal(a.children[3].name, "i");
    equal(a.attributes.map(String), [`x="1"`, `p:y="2"`]);
    equal([a.attribute("x"), a.attribute("y"), a.attribute("y", "urn:p")], ["1", null, "2"]);
    equal([a.text, a.line, a.children[4].line === null || a.children[4].line > 0], ["t\n", 1, true]);
    equal(a.parent.isSameNode(doc), true);
    equal(a.children[1].isSameNode(a.children[1]), true);
    equal(a.isSameNode(doc), false);
    equal(a.isSameNode({}), false);
    equal(a.children[1].root.isSameNode(doc), true);
    equal(doc.parent, null);
    equal(a.typedValue, ["t\n"]);
    equal(doc.xpath("count(//node())"), [6]);
  },

  "documents in other encodings"({ pegnix }) {
    const latin1 = Uint8Array.from(`<?xml version="1.0" encoding="ISO-8859-1"?><a>ä</a>`, (c) => c.charCodeAt(0));
    equal(pegnix.parse(latin1).text, "ä");
    equal(pegnix.parse(latin1.buffer).text, "ä");
    // A string has no encoding any more, whatever it says.
    const text = `<?xml version="1.0" encoding="ISO-8859-1"?><a>ä€😀</a>`;
    equal(pegnix.parse(text).text, "ä€😀");
    equal(pegnix.xpath("string(doc('urn:a'))", { resources: { files: { "urn:a": text } } }), ["ä€😀"]);
    fails("PGNX0003", () => pegnix.parse(new Uint8Array([60, 97, 62, 255, 60, 47, 97, 62])));
  },

  "errors have a place"({ pegnix }) {
    const error = fails("PGNX0003", () => pegnix.parse("<a>\n  <b></a>"));
    equal([error.category, error.line, error.namespace], ["input", 2, "urn:pegnix:errors"]);
    equal(error.message.startsWith("[PGNX0003] "), true);
    const syntax = fails("XPST0003", () => pegnix.xpath("1 +\n +"));
    equal([syntax.category, syntax.line, syntax.namespace], ["static", 2, "http://www.w3.org/2005/xqt-errors"]);
    const raised = fails("mine", () => pegnix.xpath("error(QName('urn:e', 'e:mine'), 'why', (1, 'x'))"));
    equal([raised.namespace, raised.reason, raised.value], ["urn:e", "why", [1, "x"]]);
    const node = pegnix.parse("<a>7</a>");
    const value = fails("FOER0000", () => pegnix.xpath("error((), 'x', .)", { context: node })).value;
    equal(value[0].text, "7");
  },

  "values from XPath"({ pegnix }) {
    const value = (text) => pegnix.xpath(text);
    equal(value("()"), []);
    equal(value("1, 1.5e0, xs:float('0.5'), 'a', true()"), [1, 1.5, 0.5, "a", true]);
    equal(value("-0e0, xs:double('INF'), xs:double('NaN')"), [-0, Infinity, NaN]);
    equal(value("9007199254740991, 9007199254740992, -9007199254740993"), [9007199254740991, 9007199254740992n, -9007199254740993n]);
    equal(value("1.0, 1.5"), [new Atomic("decimal", "1"), new Atomic("xs:decimal", "1.5")]);
    equal(value("xs:untypedAtomic('u'), xs:anyURI('urn:x'), xs:token('t')"), ["u", "urn:x", "t"]);
    equal(value("xs:date('2020-02-29'), xs:dayTimeDuration('PT1H'), xs:hexBinary('0aff')"), [
      new Atomic("date", "2020-02-29"),
      new Atomic("dayTimeDuration", "PT1H"),
      new Atomic("hexBinary", "0AFF"),
    ]);
    const [name] = value("xs:QName('xs:int')");
    equal([name.type, name.value, name.prefix], ["QName", "Q{http://www.w3.org/2001/XMLSchema}int", "xs"]);
    const [array] = value("[1, (2, 3), []]");
    equal(array, new XdmArray([1, [2, 3], new XdmArray()]));
    equal([array.length, [...array][1]], [3, [2, 3]]);
    const [map] = value("map { 'a': (1, 2), 2: map {}, 'b': () }");
    equal([map.size, map.get("a"), map.get(2), map.get("b")], [3, [1, 2], [new Map()], []]);
    const [f] = value("concat#3");
    equal([f.name, f.arity], ["Q{http://www.w3.org/2005/xpath-functions}concat", 3]);
  },

  "values for XPath"({ pegnix }) {
    const type = (v, test) => pegnix.xpath(`$v instance of ${test}`, { variables: { v } })[0];
    equal(type(1, "xs:integer"), true);
    equal(type(-0, "xs:double"), true);
    equal(type(1.5, "xs:double"), true);
    equal(type(2 ** 60, "xs:double"), true);
    equal(type(NaN, "xs:double"), true);
    equal(type(2n ** 70n, "xs:integer"), true);
    equal(type("a", "xs:string"), true);
    equal(type(null, "empty-sequence()"), true);
    equal(type([1, [2, undefined, [3]]], "xs:integer+"), true);
    equal(type(new Date(0), "xs:dateTime"), true);
    equal(type(new Uint8Array(3), "xs:base64Binary"), true);
    equal(type({ a: 1, b: [1, 2] }, "map(xs:string, xs:integer+)"), true);
    equal(type(new Map([[1, "a"], [new Atomic("date", "2020-01-01"), "b"]]), "map(xs:anyAtomicType, xs:string)"), true);
    equal(type(new XdmArray([1, [1, 2]]), "array(xs:integer+)"), true);
    equal(type(new Atomic("xs:unsignedByte", "255"), "xs:unsignedByte"), true);
    equal(type(new Atomic("QName", "Q{urn:a}b", "p"), "xs:QName"), true);
    const [back] = pegnix.xpath("$v", { variables: { v: new Uint8Array([0, 255, 7]) } });
    equal(back, new Atomic("base64Binary", "AP8H"));
    equal(pegnix.xpath("$v", { variables: { v: new Date(Date.UTC(2024, 1, 29, 12, 0, 0, 5)) } })[0].value, "2024-02-29T12:00:00.005Z");
    const long = "x".repeat(70000) + "ä";
    equal(pegnix.xpath("string-length($v)", { variables: new Map([["v", long]]) }), [70001]);
    const bytes = new Uint8Array(20000).fill(1);
    equal(pegnix.xpath("string-length(string($v))", { variables: { v: bytes } }), [26668]);
  },

  "values that do not exist"({ pegnix }) {
    const use = (v) => () => pegnix.xpath("$v", { variables: { v } });
    fails("PGNX0005", use(Symbol("a")));
    fails("PGNX0005", use(() => 1));
    fails("PGNX0005", use(new Set([1])));
    fails("PGNX0005", use("a\0b"));
    fails("PGNX0005", use("\ud800"));
    fails("PGNX0005", use(new Date(NaN)));
    fails("PGNX0005", use(new Atomic("color", "red")));
    fails("PGNX0005", use(new Map([[new XdmArray(), 1]])));
    fails("FORG0001", use(new Atomic("date", "2021-02-29")));
    fails("FORG0001", use(new Atomic("byte", "128")));
    const cycle = [];
    cycle.push(cycle);
    fails("PGNX0005", use(cycle));
    const object = {};
    object.self = object;
    fails("PGNX0005", use(object));
    // The result would be too deep, or too large although its parts are the same.
    const error = fails("PGNX0001", () => pegnix.xpath("fold-left(1 to 500, 1, function($a, $b) { [$a] })"));
    equal(error.category, "limit");
    equal(fails("XPDY0130", () => pegnix.xpath("fold-left(1 to 40, 1, function($a, $b) { [$a, $a] })")).category, "limit");
    equal(pegnix.xpath("1 + 1"), [2]);
  },

  "nodes and functions go back"({ pegnix }) {
    const doc = pegnix.parse("<a><b>1</b><b>2</b></a>");
    const all = pegnix.xpath("//b", { context: doc });
    equal(pegnix.xpath("$all ! string()", { variables: { all } }), ["1", "2"]);
    equal(pegnix.xpath("$b is $doc/a/b[2]", { variables: { b: all[1], doc } }), [true]);
    equal(all[0].xpath("../b[2]/text()").map(String), ["2"]);
    const [f] = pegnix.xpath("let $n := 10 return function($x) { $x + $n }");
    equal([f.name, f.arity], [null, 1]);
    equal(pegnix.xpath("$f(5)", { variables: { f } }), [15]);
    const [map] = pegnix.xpath("map { 'f': upper-case#1 }");
    equal(pegnix.xpath("$m?f('a')", { variables: { m: map } }), ["A"]);
    const q = pegnix.query("declare function local:f($x) { $x * 2 }; local:f#1").value[0];
    equal(pegnix.xpath("$q(4)", { variables: { q } }), [8]);
  },

  "expressions that are used again"({ pegnix }) {
    const options = { variables: ["n", "p:m"], namespaces: { p: "urn:p", "": "urn:d" } };
    const expression = pegnix.compileXPath("$n + $p:m + count(//a)", options);
    const doc = pegnix.parse("<a xmlns='urn:d'><a/></a>");
    equal(expression.evaluate(doc, { variables: { n: 1, "p:m": 10 } }), [13]);
    equal(expression.evaluate(doc, { variables: { n: 2, "Q{urn:p}m": 20 } }), [24]);
    fails("PGNX0005", () => expression.evaluate(doc, { variables: { n: 1, x: 1 } }));
    fails("XPDY0002", () => expression.evaluate(undefined, { variables: { n: 1, "p:m": 1 } }));
    fails("PGNX0005", () => expression.evaluate([1, 2], { variables: { n: 1, "p:m": 1 } }));
    expression.free();
    expression.free();
    equal(fails("PGNX0005", () => expression.evaluate(doc)).reason, "the object has been freed");
  },

  "settings of expressions"({ pegnix }) {
    const now = new Date(Date.UTC(2021, 2, 4, 23, 0, 0));
    equal(pegnix.xpath("string(current-date())", { now, timezone: 120 }), ["2021-03-05+02:00"]);
    equal(pegnix.xpath("string(current-dateTime())", { now, timezone: -570 }), ["2021-03-04T13:30:00-09:30"]);
    equal(/-05:00$/.test(pegnix.xpath("string(current-time())", { timezone: -300 })[0]), true);
    equal(pegnix.xpath("string(current-dateTime())", { now: "2021-03-04T01:02:03Z" }), ["2021-03-04T01:02:03Z"]);
    const year = pegnix.xpath("year-from-date(current-date())")[0];
    equal(Math.abs(year - new Date().getUTCFullYear()) <= 1, true);
    equal(pegnix.xpath("static-base-uri()", { baseUri: "http://e.org/x" }), ["http://e.org/x"]);
    const collation = "http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive";
    equal(pegnix.xpath("'A' = 'a'", { collation }), [true]);
    fails("FOCH0002", () => pegnix.xpath("1", { collation: "urn:none" }));
    fails("PGNX0005", () => pegnix.xpath("1", { timezone: 900 }));
    fails("PGNX0005", () => pegnix.xpath("1", { timezone: "Z" }));
    fails("PGNX0005", () => pegnix.xpath("1", { colation: "x" }));
    fails("PGNX0005", () => pegnix.xpath("1", { namespaces: { "1": "x" } }));
    fails("FORG0001", () => pegnix.xpath("1", { now: "yesterday" }));
    const seen = [];
    equal(pegnix.xpath("trace((1, 2), 'l')", { onTrace: (value, label) => seen.push([label, value]) }), [1, 2]);
    equal(seen, [["l", [1, 2]]]);
  },

  "limits"({ pegnix }) {
    equal(fails("XPDY0130", () => pegnix.xpath("count(1 to 100000)!(for $i in 1 to . return $i)", { maxSteps: 1000 })).category, "limit");
    equal(fails("XPDY0130", () => pegnix.parse("<a>".repeat(500) + "</a>".repeat(500), { maxSteps: 100 })).category, "limit");
    const f = "let $f := function($f, $n) { if ($n = 0) then 0 else 1 + $f($f, $n - 1) } return $f($f, $n)";
    equal(pegnix.xpath(f, { variables: { n: 100 } }), [100]);
    equal(fails("XPDY0130", () => pegnix.xpath(f, { variables: { n: 1000000 } })).category, "limit");
    equal(fails("PGNX0001", () => pegnix.xpath(`${"(".repeat(50000)}1${")".repeat(50000)}`)).category, "limit");
    fails("PGNX0005", () => pegnix.xpath("1", { maxSteps: -1 }));
    equal(pegnix.xpath("string-length(string-join((1 to 200000) ! 'abcde'))"), [1000000]);
  },

  "resources"({ pegnix }) {
    const files = { "urn:t": "one\ntwo", "urn:b": new Uint8Array([228]), "urn:d": pegnix.parse("<d/>"), "http://e/x.xml": "<x/>" };
    const resources = pegnix.resources({
      files,
      collections: { "": [files["urn:d"], 1], "urn:c": [files["urn:d"]] },
      environment: { HOME: "here" },
    });
    const value = (text, options = {}) => pegnix.xpath(text, { resources, ...options });
    equal(value("unparsed-text-lines('urn:t')"), ["one", "two"]);
    equal(value("unparsed-text('urn:b', 'iso-8859-1')"), ["ä"]);
    equal(value("name(doc('urn:d')/*)"), ["d"]);
    equal(value("doc('x.xml')/name(*)", { baseUri: "http://e/y" }), ["x"]);
    equal(value("count(collection()), count(collection('urn:c'))"), [2, 1]);
    equal(value("environment-variable('HOME'), available-environment-variables()"), ["here", "HOME"]);
    fails("FODC0002", () => value("doc('urn:none')"));
    fails("FODC0002", () => value("doc('file:///etc/passwd')"));
    equal(pegnix.xpath("available-environment-variables()"), []);
    resources.free();
    fails("PGNX0005", () => value("1"));
    fails("PGNX0005", () => pegnix.xpath("1", { resources: { file: {} } }));
    fails("PGNX0005", () => pegnix.xpath("1", { resources: { files: { a: 1 } } }));
  },

  "external entities"({ pegnix }) {
    const xml = `<!DOCTYPE a SYSTEM "a.dtd"><a>&e;</a>`;
    const files = { "http://e/a.dtd": "<!ELEMENT a (#PCDATA)><!ENTITY e 'from outside'>" };
    const uri = "http://e/a.xml";
    equal(pegnix.parse(xml, { uri, resources: { files, entities: true } }).text, "from outside");
    let unread;
    try {
      unread = pegnix.parse(xml, { uri, resources: { files } }).text;
    } catch (error) {
      unread = error.code;
    }
    equal(unread === "from outside", false);
    const partly = pegnix.parse(xml, { uri, skipUnknownEntities: true });
    equal([partly.text, partly.skippedEntities, pegnix.parse("<a/>").skippedEntities], ["", ["e"], []]);
    const lacking = { files: { [uri]: xml }, skipUnknownEntities: true };
    equal(pegnix.xpath("string(doc('http://e/a.xml'))", { resources: lacking }), [""]);
    fails("PGNX0004", () => pegnix.parse(xml, { resources: { files, entities: true }, uri: "http://other/" }));
    const result = pegnix.validateDtd(xml, { uri, resources: { files, entities: true } });
    equal([result.valid, result.document.text], [true, "from outside"]);
  },

  "inclusions"({ pegnix }) {
    const XI = `xmlns:xi="http://www.w3.org/2001/XInclude"`;
    const xml = `<a ${XI}><xi:include href="b.xml" xpointer="i"/><xi:include href="t" parse="text"><xi:fallback>-</xi:fallback></xi:include></a>`;
    const uri = "http://e/a.xml";
    const files = { [uri]: xml, "http://e/b.xml": `<b><c xml:id="i">1</c></b>`, "http://e/t": "2" };
    equal(pegnix.parse(xml, { uri, xinclude: true, resources: { files, entities: true } }).text, "12");
    equal(pegnix.parse(xml, { uri, resources: { files, entities: true } }).text, "-");
    equal(pegnix.xpath(`string(doc("${uri}"))`, { resources: { files, entities: true, xinclude: true } }), ["12"]);
    equal(pegnix.xpath(`string(doc("${uri}"))`, { resources: { files, entities: true } }), ["-"]);
    fails("PGNX0004", () => pegnix.parse(xml, { uri, xinclude: true, resources: { files } }));
    const base = (options) => {
      const c = pegnix.parse(xml, { uri, xinclude: true, resources: { files, entities: true }, ...options }).xpath("//c")[0];
      return [c.attribute("base", "http://www.w3.org/XML/1998/namespace"), c.baseUri];
    };
    equal([base(), base({ xincludeFixup: false })], [["http://e/b.xml", "http://e/b.xml"], [null, "http://e/b.xml"]]);
    fails("PGNX0009", () => pegnix.parse(`<xi:include ${XI}/>`, { xinclude: true }));
  },

  "document type definitions"({ pegnix }) {
    const dtd = "<!DOCTYPE a [<!ELEMENT a (b+)><!ELEMENT b EMPTY>]>";
    equal(pegnix.validateDtd(`${dtd}<a><b/></a>`).valid, true);
    const { valid, violations, document } = pegnix.validateDtd(`<?xml version="1.0" encoding="latin1"?>${dtd}\n<a>ä</a>`);
    equal([valid, violations.length > 0, violations[0].rule, violations[0].line], [false, true, "Element Valid", 2]);
    equal(document.text, "ä");
    equal(pegnix.validateDtd("<a/>", { maxViolations: 1 }).violations.length, 1);
  },

  "white space in element content"({ pegnix }) {
    const text = "<!DOCTYPE a [<!ELEMENT a (b)*><!ELEMENT b (#PCDATA)>]><a> <b> </b> </a>";
    equal(pegnix.xpath("string-length(.)", { context: pegnix.parse(text) }), [3]);
    equal(pegnix.xpath("string-length(.)", { context: pegnix.parse(text, { skipElementWhitespace: true }) }), [1]);
    const files = { "urn:d": text };
    equal(pegnix.xpath("string-length(doc('urn:d'))", { resources: { files } }), [3]);
    equal(pegnix.xpath("string-length(doc('urn:d'))", { resources: { files, skipElementWhitespace: true } }), [1]);
  },

  "schemas"({ pegnix }) {
    const schema = pegnix.compileSchema(
      XSD(`<xs:element name="a"><xs:complexType><xs:sequence>
             <xs:element name="n" type="xs:int" maxOccurs="9"/></xs:sequence></xs:complexType></xs:element>
           <xs:simpleType name="t"><xs:restriction base="xs:date"/></xs:simpleType>`),
    );
    const good = schema.validate("<a><n> 7 </n></a>");
    equal([good.valid, good.violations.length], [true, 0]);
    equal(good.document.xpath("data(//n)"), [7]);
    const bad = schema.validate("<a><n>x</n><m/></a>");
    equal([bad.valid, bad.document, bad.violations.length > 1, bad.violations[0].path], [false, null, true, "/a/n"]);
    equal(bad.violations[0].rule, "cvc-datatype-valid");
    equal(schema.validate("<a><n>x</n><n>y</n></a>", { maxViolations: 1 }).violations.length, 1);
    equal(schema.validate("<z/>").valid, false);
    equal(schema.validate("<z/>", { lax: true }).valid, true);
    equal(schema.validate("<z>2020-01-01</z>", { rootType: "t" }).document.children[0].typedValue, [new Atomic("date", "2020-01-01")]);
    equal(pegnix.xpath("'2020-01-01' cast as t", { schema }), [new Atomic("date", "2020-01-01")]);
    fails("PGNX0005", () => schema.validate(good.document.children[0]));
    fails("PGNX0006", () => pegnix.compileSchema(XSD(`<xs:element name="a" type="none"/>`)));
    equal(schema.warnings, []);
    const old = XSD(`<xs:complexType name="b"><xs:sequence><xs:any/></xs:sequence></xs:complexType>
      <xs:complexType name="c"><xs:complexContent><xs:restriction base="b"><xs:sequence>
        <xs:element name="x" type="xs:int"/></xs:sequence></xs:restriction></xs:complexContent></xs:complexType>`);
    fails("PGNX0006", () => pegnix.compileSchema(old));
    const tolerant = pegnix.compileSchema(old, { allowUndeclared: true });
    equal(tolerant.warnings.length, 1);
    equal(tolerant.validate("<e><x>1</x></e>", { rootType: "c" }).valid, true);
    fails("XPDY0130", () => schema.validate("<a><n>1</n></a>", { maxSteps: 2 }));
    fails("PGNX0005", () => pegnix.xpath("1", { schema: {} }));
  },

  "schemas in several documents"({ pegnix }) {
    const main = XSD(`<xs:include schemaLocation="types.xsd"/><xs:element name="a" type="t"/>`);
    const files = { "http://e/types.xsd": XSD(`<xs:simpleType name="t"><xs:restriction base="xs:int"/></xs:simpleType>`) };
    const schema = pegnix.compileSchema(main, { uri: "http://e/main.xsd", resources: { files } });
    equal([schema.validate("<a>1</a>").valid, schema.validate("<a>b</a>").valid], [true, false]);
    const other = pegnix.compileSchema([main.replace(/<xs:include[^>]*>/, ""), files["http://e/types.xsd"]]);
    equal(other.validate("<a>1</a>").valid, true);
    fails("PGNX0006", () => pegnix.compileSchema(main));
  },

  "transformations"({ pegnix }) {
    const sheet = pegnix.compileStylesheet(
      XSL(`<xsl:param name="p" select="0"/><xsl:output omit-xml-declaration="yes"/>
           <xsl:template match="/"><xsl:message>hello</xsl:message><o><xsl:value-of select="$p, //b"/></o></xsl:template>`),
    );
    const seen = [];
    const result = sheet.transform("<a><b>1</b></a>", { parameters: { p: 5 }, onMessage: ({ text }) => seen.push(text) });
    equal([result.text, String(result), seen], ["<o>5 1</o>", "<o>5 1</o>", ["hello"]]);
    equal([result.messages[0].text, result.messages[0].terminate, result.steps > 0], ["hello", false, true]);
    equal(result.principal.value[0].children[0].name, "o");
    equal(new TextDecoder().decode(result.principal.bytes), "<o>5 1</o>");
    equal(sheet.transform(pegnix.parse("<a/>")).text, "<o>0</o>");
    result.free();
    fails("PGNX0005", () => result.text);
    fails("XTMM9000", () => pegnix.transform(XSL(`<xsl:template match="/"><xsl:message terminate="yes">m</xsl:message></xsl:template>`), "<a/>"));
    const error = fails("XTSE0010", () => pegnix.compileStylesheet(XSL("\n<xsl:none/>"), { uri: "http://e/s.xsl" }));
    equal([error.line, error.module], [2, "http://e/s.xsl"]);
  },

  "choices of the host for stylesheets"({ pegnix }) {
    const raw = XSL(`<xsl:output method="html"/><xsl:template match="/">
      <xsl:text disable-output-escaping="yes">&lt;b></xsl:text>&lt;&#x9f;</xsl:template>`);
    equal(pegnix.transform(raw, "<a/>").text, "&lt;b&gt;&lt;&#x9F;");
    const sheet = pegnix.compileStylesheet(raw, { unescapedOutput: true });
    equal([sheet.warnings, sheet.transform("<a/>").text], [[], "<b>&lt;&#x9F;"]);
    fails("SERE0014", () => sheet.transform("<a/>", { htmlVersion: "4.01" }).text);
    const twice = XSL(`<xsl:mode streamable="yes"/><xsl:template match="/"><a b="{count(//a)}" c="{count(//b)}"/></xsl:template>`);
    equal(pegnix.transform(twice, "<a/>").text.endsWith(`<a b="1" c="0"/>`), true);
    fails("XTSE3430", () => pegnix.compileStylesheet(twice, { checkStreamability: true }));
    // Documents are in memory.
    const feature = XSL(`<xsl:template match="/"><a b="{system-property('xsl:supports-streaming')}"/></xsl:template>`);
    equal(pegnix.compileStylesheet(feature, { checkStreamability: true }).transform("<a/>").text.endsWith(`<a b="no"/>`), true);
    const pack = (version) => `<xsl:package name="urn:p" package-version="${version}" version="3.0"
      xmlns:xsl="http://www.w3.org/1999/XSL/Transform"><xsl:template name="t" visibility="public">${version}</xsl:template></xsl:package>`;
    const uses = XSL(`<xsl:use-package name="urn:p"/><xsl:template match="/"><o><xsl:call-template name="t"/></o></xsl:template>`);
    const found = (options) => pegnix.compileStylesheet(uses, { packages: [pack("1.10"), pack("1.9")], ...options }).transform("<a/>").text;
    equal(found({}).endsWith("<o>1.10</o>"), true);
    equal(found({ lowestPackageVersions: true }).endsWith("<o>1.9</o>"), true);
    const french = { resources: { defaultLanguage: "fr-CA" } };
    equal(pegnix.xpath("default-language(), format-integer(21, 'w')", french), ["fr-CA", "vingt-et-un"]);
    fails("FORG0001", () => pegnix.xpath("1", { resources: { defaultLanguage: "?" } }));
  },

  "ways to start a transformation"({ pegnix }) {
    const sheet = XSL(
      `<xsl:template name="t"><xsl:param name="x"/><xsl:param name="y" tunnel="yes"/><t><xsl:value-of select="$x, $y"/></t></xsl:template>
       <xsl:template match="." mode="p:m"><m><xsl:value-of select="."/></m></xsl:template>
       <xsl:function name="p:f" visibility="public"><xsl:param name="a"/><xsl:param name="b"/><xsl:sequence select="$a + $b"/></xsl:function>
       <xsl:output omit-xml-declaration="yes"/>`,
      `xmlns:p="urn:p" exclude-result-prefixes="p"`,
    );
    const namespaces = { p: "urn:p" };
    const run = (options) => pegnix.transform(sheet, null, options);
    equal(run({ initialTemplate: "t", templateParameters: { x: 1 }, tunnelParameters: { y: 2 } }).text, "<t>1 2</t>");
    equal(run({ initialMode: "p:m", namespaces, selection: [1, 2] }).text, "<m>1</m><m>2</m>");
    const sum = run({ initialFunction: "Q{urn:p}f", arguments: [1, 2], buildTree: false });
    equal(sum.principal.value, [3]);
    fails("PGNX0005", () => run({ initialTemplate: "p:t" }));
    fails("XTDE0040", () => run({ initialTemplate: "none" }));
  },

  "stylesheets with several modules and results"({ pegnix }) {
    const sheet = XSL(
      `<xsl:import href="lib.xsl"/><xsl:param name="s" static="yes" select="1"/>
       <xsl:template match="/"><xsl:result-document href="two.xml"><two s="{$s}"/></xsl:result-document></xsl:template>`,
    );
    const files = { "http://e/lib.xsl": XSL(`<xsl:output omit-xml-declaration="yes"/>`) };
    const result = pegnix.transform(sheet, "<a/>", {
      uri: "http://e/main.xsl",
      resources: { files },
      staticParameters: { s: 7 },
      outputUri: "http://out/one.xml",
    });
    equal(result.principal, null);
    equal(result.text, "");
    equal(result.secondary.map(({ uri, text }) => [uri, text]), [["http://out/two.xml", `<two s="7"/>`]]);
    fails("XTSE0165", () => pegnix.compileStylesheet(sheet, { uri: "http://e/main.xsl" }));
  },

  "queries"({ pegnix }) {
    const query = pegnix.compileQuery(
      `import module namespace m = "urn:m"; declare variable $n external := 1;
       <r>{ for $i in 1 to $n order by $i descending return <i>{ m:twice($i), string(.) }</i> }</r>`,
      { modules: [{ namespace: "urn:m", text: `module namespace m = "urn:m"; declare function m:twice($x) { 2 * $x };` }] },
    );
    const doc = pegnix.parse("<a>c</a>");
    const result = query.execute(doc, { variables: { n: 2 } });
    equal([result.text, String(result)], ["<r><i>4 c</i><i>2 c</i></r>", "<r><i>4 c</i><i>2 c</i></r>"]);
    equal([result.value[0].children.length, result.steps > 0], [2, true]);
    equal(query.execute(doc).text, "<r><i>2 c</i></r>");
    fails("PGNX0005", () => query.execute(doc, { variables: { none: 1 } }));
    const json = pegnix.query(
      `declare namespace output = "http://www.w3.org/2010/xslt-xquery-serialization";
       declare option output:method "json"; map { "a": [1, 2] }`,
    );
    equal([json.text, json.bytes.length], [`{"a":[1,2]}`, 11]);
    const scope = { namespaces: { p: "urn:p" }, variables: { "p:v": 3 } };
    equal(pegnix.query("declare variable $p:v external; $p:v + 1", scope).value, [4]);
    equal(pegnix.compileQuery("$v", { variables: ["v"] }).execute(null, { variables: { v: 1 } }).value, [1]);
    fails("XQST0059", () => pegnix.query(`import module "urn:none"; 1`));
    const schemas = XSD(`<xs:element name="a" type="xs:int"/>`, `targetNamespace="urn:s"`);
    equal(pegnix.query(`import schema namespace s = "urn:s"; data(validate { <s:a>5</s:a> })`, { schemas }).value, [5]);
  },

  "versions of XML"({ pegnix }) {
    const later = { xmlVersion: "1.1" };
    equal(pegnix.xpath("codepoints-to-string(7)", later), ["\u0007"]);
    equal(pegnix.xpath("string-to-codepoints(parse-json('\"\\u0001\"'))", later), [1]);
    fails("FOCH0001", () => pegnix.xpath("codepoints-to-string(7)", { xmlVersion: "1.0" }));
    fails("FOCH0001", () => pegnix.xpath("codepoints-to-string(7)"));
    fails("PGNX0005", () => pegnix.xpath("1", { xmlVersion: "1.2" }));
    fails("PGNX0005", () => pegnix.xpath("1", { xmlVersion: 1.1 }));
    const query = `declare namespace output = "http://www.w3.org/2010/xslt-xquery-serialization";
      declare option output:undeclare-prefixes "yes"; <a xmlns:p="u"><b xmlns:p="">&#x7;</b></a>`;
    equal(pegnix.query(query, later).text, `<a xmlns:p="u"><b xmlns:p="">&#x7;</b></a>`);
    equal(pegnix.query(new TextEncoder().encode("string-to-codepoints('\u0007\u0085')"), later).value, [7, 10]);
    fails("XQST0085", () => pegnix.query(query));
    const sheet = `<o xsl:version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
      <xsl:value-of select="string-to-codepoints(codepoints-to-string(7))"/></o>`;
    equal(pegnix.transform(sheet, "<a/>", later).text.includes("<o>7</o>"), true);
    fails("FOCH0001", () => pegnix.transform(sheet, "<a/>"));
  },

  "functions that run other programs"({ pegnix }) {
    const sheet = XSL(`<xsl:template match="/"><o/></xsl:template>`);
    const xslt = "transform(map { 'stylesheet-text': $s, 'source-node': . })?output ! name(*)";
    equal(pegnix.xpath(xslt, { context: pegnix.parse("<a/>"), variables: { s: sheet } }), ["o"]);
    const files = { "urn:loc": `module namespace m = "urn:m"; declare variable $m:v := 42;` };
    const module = "load-xquery-module('urn:m', map { 'location-hints': 'urn:loc' })?variables?*";
    equal(pegnix.xpath(module, { resources: { files } }), [42]);
  },

  "serialization"({ pegnix }) {
    const doc = pegnix.parse("<a><b/><c>x</c></a>");
    equal(pegnix.serialize(doc), "<a><b/><c>x</c></a>");
    equal(doc.serialize({ indent: true }).split("\n").map((line) => line.trim()), ["<a>", "<b/>", "<c>x</c>", "</a>"]);
    equal(pegnix.serialize({ a: new XdmArray([1, [], "x"]) }, { method: "json" }), `{"a":[1,null,"x"]}`);
    equal(pegnix.serialize([1, 2], { itemSeparator: "|" }), "1|2");
    equal(pegnix.serialize(doc, { omitXmlDeclaration: false, standalone: true }).includes(`standalone="yes"`), true);
    equal(pegnix.serialize([]), "");
    fails("SENR0001", () => pegnix.serialize(new Map()));
    fails("SEPM0016", () => pegnix.serialize(1, { method: "none" }));
  },

  "two instances do not share anything"({ pegnix, start }) {
    const other = start();
    const doc = pegnix.parse("<a/>");
    equal(fails("PGNX0005", () => other.xpath("$d", { variables: { d: doc } })).reason.includes("another instance"), true);
    equal(doc.isSameNode(other.parse("<a/>")), false);
    other.close();
    fails("PGNX0005", () => other.xpath("1"));
    equal(pegnix.xpath("1"), [1]);
  },

  "an instance survives a crash"({ start }) {
    const other = start({ stack: 14 << 20 });
    const doc = other.parse("<a/>");
    const deep = "let $f := function($f, $n) { if ($n = 0) then 0 else 1 + $f($f, $n - 1) } return $f($f, 1000000)";
    const error = (() => {
      try {
        return other.xpath(deep) && null;
      } catch (e) {
        return e;
      }
    })();
    // Whichever of the two stacks is full first.
    equal(error.category, "limit");
    equal(["PGNX0001", "XPDY0130"].includes(error.code), true);
    equal(other.xpath("1 + 1"), [2]);
    if (error.code === "PGNX0001") {
      equal(fails("PGNX0005", () => doc.children).reason.includes("crash"), true);
      doc.free();
    }
    equal(other.parse("<b/>").children[0].name, "b");
    fails("PGNX0005", () => start({ stack: 1000 }));
  },

  "memory is given back"({ start }) {
    const other = start();
    const doc = other.parse(`<a>${"<b>text</b>".repeat(20000)}</a>`);
    const measure = () => {
      for (let i = 0; i < 30; i += 1) {
        const nodes = doc.xpath("//b");
        nodes[0].free();
        const copy = other.parse(`<a>${"<b>text</b>".repeat(5000)}</a>`);
        copy.free();
      }
    };
    measure();
    const result = other.xpath("count(//b)", { context: doc });
    equal(result, [20000]);
    const nodes = doc.xpath("//b");
    nodes[1].free();
    fails("PGNX0005", () => nodes[0].text);
    equal(doc.children.length, 1);
  },

  "the garbage collector frees things"({ start, collect }) {
    if (collect === undefined) return undefined;
    const other = start();
    const document = `<a>${"x".repeat(1 << 20)}</a>`;
    return (async () => {
      // 1 GiB in all, which would not fit next to each other for long.
      for (let i = 0; i < 1000; i += 1) {
        other.parse(document);
        if (i % 50 === 49) await collect();
      }
      equal(other.xpath("1"), [1]);
    })();
  },

  "the format of requests"() {
    const value = { a: [null, true, false, 1.5, -0, "ä€😀\0", new Uint8Array([1, 2])], __proto__: null, "": {} };
    equal(decode(encode(value)), value);
    equal(decode(encode("﻿a")).length, 2);
    equal(decode(encode("é".repeat(5000))).length, 5000);
    const deep = (n) => (n === 0 ? 1 : [deep(n - 1)]);
    equal(show(decode(encode(deep(256)))).length > 256, true);
    let error = null;
    try {
      encode(deep(257));
    } catch (e) {
      error = e;
    }
    equal(error instanceof RangeError, true);
  },

  "objects are not made by hand"({ pegnix }) {
    for (const type of [api.Node, api.Expression, api.Result, api.Schema, api.TransformResult]) {
      let error = null;
      try {
        new type();
      } catch (e) {
        error = e;
      }
      equal(error instanceof TypeError, true);
    }
    if (Symbol.dispose) {
      const doc = pegnix.parse("<a/>");
      doc[Symbol.dispose]();
      fails("PGNX0005", () => doc.text);
    }
  },
};

/**
 * Runs all tests.
 * @param {WebAssembly.Module} module
 * @param {(line: string) => void} say
 * @param {() => Promise<void>} [collect] collects garbage
 * @returns {Promise<number>} how many tests failed
 */
export async function run(module, say, collect) {
  const pegnix = new Pegnix(module, {}, await Program.start(module));
  const start = (options) => new Pegnix(module, options);
  let failed = 0;
  for (const [name, test] of Object.entries(tests)) {
    try {
      await test({ pegnix, start, collect });
      say(`ok      ${name}`);
    } catch (error) {
      failed += 1;
      say(`FAILED  ${name}\n     ${error.stack ?? error}`);
    }
  }
  say(failed === 0 ? `all ${Object.keys(tests).length} tests passed` : `${failed} tests failed`);
  return failed;
}
