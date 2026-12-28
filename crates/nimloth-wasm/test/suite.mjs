// The tests of the JavaScript API. They need nothing but the language, so
// that they run in Node.js, Deno, Bun and browsers.

import * as api from "../js/nimloth.js";
import { Program } from "../js/wasi.js";
import { decode, encode } from "../js/wire.js";
import { functionTests } from "./functions.mjs";
import { streamTests } from "./streams.mjs";

const { Atomic, Node, Nimloth, NimlothError, XdmArray, XdmFunction } = api;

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
  if (!(error instanceof NimlothError)) throw error;
  equal(error.code, code);
  return error;
}

export const tests = {
  "the module says what it is"({ nimloth }) {
    equal(/^\d+\.\d+\.\d+$/.test(nimloth.version), true);
    equal(/^\d+\.0\.0$/.test(nimloth.unicodeVersion), true);
  },

  "documents and nodes"({ nimloth }) {
    const doc = nimloth.parse(`<p:a xmlns:p="urn:p" x="1" p:y="2">t<b/>\n<?i c?><!--d--></p:a>`, { uri: "urn:doc" });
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

  "documents in other encodings"({ nimloth }) {
    const latin1 = Uint8Array.from(`<?xml version="1.0" encoding="ISO-8859-1"?><a>ä</a>`, (c) => c.charCodeAt(0));
    equal(nimloth.parse(latin1).text, "ä");
    equal(nimloth.parse(latin1.buffer).text, "ä");
    // A string has no encoding any more, whatever it says.
    const text = `<?xml version="1.0" encoding="ISO-8859-1"?><a>ä€😀</a>`;
    equal(nimloth.parse(text).text, "ä€😀");
    equal(nimloth.xpath("string(doc('urn:a'))", { resources: { files: { "urn:a": text } } }), ["ä€😀"]);
    fails("NMLT0003", () => nimloth.parse(new Uint8Array([60, 97, 62, 255, 60, 47, 97, 62])));
  },

  "errors have a place"({ nimloth }) {
    const error = fails("NMLT0003", () => nimloth.parse("<a>\n  <b></a>"));
    equal([error.category, error.line, error.namespace], ["input", 2, "urn:nimloth:errors"]);
    equal(error.message.startsWith("[NMLT0003] "), true);
    const syntax = fails("XPST0003", () => nimloth.xpath("1 +\n +"));
    equal([syntax.category, syntax.line, syntax.namespace], ["static", 2, "http://www.w3.org/2005/xqt-errors"]);
    const raised = fails("mine", () => nimloth.xpath("error(QName('urn:e', 'e:mine'), 'why', (1, 'x'))"));
    equal([raised.namespace, raised.reason, raised.value], ["urn:e", "why", [1, "x"]]);
    const node = nimloth.parse("<a>7</a>");
    const value = fails("FOER0000", () => nimloth.xpath("error((), 'x', .)", { context: node })).value;
    equal(value[0].text, "7");
  },

  "values from XPath"({ nimloth }) {
    const value = (text) => nimloth.xpath(text);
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

  "values for XPath"({ nimloth }) {
    const type = (v, test) => nimloth.xpath(`$v instance of ${test}`, { variables: { v } })[0];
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
    equal(nimloth.xpath("prefix-from-QName($v)", { variables: { v: new Atomic("QName", "Q{urn:a}b", "") } }), []);
    fails("NMLT0005", () => nimloth.xpath("$v", { variables: { v: new Atomic("QName", "Q{urn:a}b", "1p") } }));
    // A prefix without a namespace would make documents that are not well-formed.
    fails("NMLT0005", () => nimloth.xpath("$v", { variables: { v: new Atomic("QName", "b", "p") } }));
    equal(type(new Atomic("QName", "b", ""), "xs:QName"), true);
    equal(type(new Atomic("QName", "b"), "xs:QName"), true);
    const [back] = nimloth.xpath("$v", { variables: { v: new Uint8Array([0, 255, 7]) } });
    equal(back, new Atomic("base64Binary", "AP8H"));
    equal(nimloth.xpath("$v", { variables: { v: new Date(Date.UTC(2024, 1, 29, 12, 0, 0, 5)) } })[0].value, "2024-02-29T12:00:00.005Z");
    const long = "x".repeat(70000) + "ä";
    equal(nimloth.xpath("string-length($v)", { variables: new Map([["v", long]]) }), [70001]);
    const bytes = new Uint8Array(20000).fill(1);
    equal(nimloth.xpath("string-length(string($v))", { variables: { v: bytes } }), [26668]);
  },

  "values that do not exist"({ nimloth }) {
    const use = (v) => () => nimloth.xpath("$v", { variables: { v } });
    fails("NMLT0005", use(Symbol("a")));
    fails("NMLT0005", use(() => 1));
    fails("NMLT0005", use(new Set([1])));
    fails("NMLT0005", use("a\0b"));
    fails("NMLT0005", use("\ud800"));
    fails("NMLT0005", use(new Date(NaN)));
    fails("NMLT0005", use(new Atomic("color", "red")));
    fails("NMLT0005", use(new Map([[new XdmArray(), 1]])));
    fails("FORG0001", use(new Atomic("date", "2021-02-29")));
    fails("FORG0001", use(new Atomic("byte", "128")));
    const cycle = [];
    cycle.push(cycle);
    fails("NMLT0005", use(cycle));
    const object = {};
    object.self = object;
    fails("NMLT0005", use(object));
    // The result would be too deep, or too large although its parts are the same.
    const error = fails("NMLT0001", () => nimloth.xpath("fold-left(1 to 500, 1, function($a, $b) { [$a] })"));
    equal(error.category, "limit");
    equal(fails("XPDY0130", () => nimloth.xpath("fold-left(1 to 40, 1, function($a, $b) { [$a, $a] })")).category, "limit");
    equal(nimloth.xpath("1 + 1"), [2]);
  },

  "nodes and functions go back"({ nimloth }) {
    const doc = nimloth.parse("<a><b>1</b><b>2</b></a>");
    const all = nimloth.xpath("//b", { context: doc });
    equal(nimloth.xpath("$all ! string()", { variables: { all } }), ["1", "2"]);
    equal(nimloth.xpath("$b is $doc/a/b[2]", { variables: { b: all[1], doc } }), [true]);
    equal(all[0].xpath("../b[2]/text()").map(String), ["2"]);
    const [f] = nimloth.xpath("let $n := 10 return function($x) { $x + $n }");
    equal([f.name, f.arity], [null, 1]);
    equal(nimloth.xpath("$f(5)", { variables: { f } }), [15]);
    const [map] = nimloth.xpath("map { 'f': upper-case#1 }");
    equal(nimloth.xpath("$m?f('a')", { variables: { m: map } }), ["A"]);
    const q = nimloth.query("declare function local:f($x) { $x * 2 }; local:f#1").value[0];
    equal(nimloth.xpath("$q(4)", { variables: { q } }), [8]);
  },

  "expressions that are used again"({ nimloth }) {
    const options = { variables: ["n", "p:m"], namespaces: { p: "urn:p", "": "urn:d" } };
    const expression = nimloth.compileXPath("$n + $p:m + count(//a)", options);
    const doc = nimloth.parse("<a xmlns='urn:d'><a/></a>");
    equal(expression.evaluate(doc, { variables: { n: 1, "p:m": 10 } }), [13]);
    equal(expression.evaluate(doc, { variables: { n: 2, "Q{urn:p}m": 20 } }), [24]);
    fails("NMLT0005", () => expression.evaluate(doc, { variables: { n: 1, x: 1 } }));
    fails("XPDY0002", () => expression.evaluate(undefined, { variables: { n: 1, "p:m": 1 } }));
    fails("NMLT0005", () => expression.evaluate([1, 2], { variables: { n: 1, "p:m": 1 } }));
    expression.free();
    expression.free();
    equal(fails("NMLT0005", () => expression.evaluate(doc)).reason, "the object has been freed");
  },

  "settings of expressions"({ nimloth }) {
    const now = new Date(Date.UTC(2021, 2, 4, 23, 0, 0));
    equal(nimloth.xpath("string(current-date())", { now, timezone: 120 }), ["2021-03-05+02:00"]);
    equal(nimloth.xpath("string(current-dateTime())", { now, timezone: -570 }), ["2021-03-04T13:30:00-09:30"]);
    equal(/-05:00$/.test(nimloth.xpath("string(current-time())", { timezone: -300 })[0]), true);
    equal(nimloth.xpath("string(current-dateTime())", { now: "2021-03-04T01:02:03Z" }), ["2021-03-04T01:02:03Z"]);
    const year = nimloth.xpath("year-from-date(current-date())")[0];
    equal(Math.abs(year - new Date().getUTCFullYear()) <= 1, true);
    equal(nimloth.xpath("static-base-uri()", { baseUri: "http://e.org/x" }), ["http://e.org/x"]);
    const collation = "http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive";
    equal(nimloth.xpath("'A' = 'a'", { collation }), [true]);
    fails("FOCH0002", () => nimloth.xpath("1", { collation: "urn:none" }));
    fails("NMLT0005", () => nimloth.xpath("1", { timezone: 900 }));
    fails("NMLT0005", () => nimloth.xpath("1", { timezone: "Z" }));
    fails("NMLT0005", () => nimloth.xpath("1", { colation: "x" }));
    fails("NMLT0005", () => nimloth.xpath("1", { namespaces: { "1": "x" } }));
    fails("FORG0001", () => nimloth.xpath("1", { now: "yesterday" }));
    const seen = [];
    equal(nimloth.xpath("trace((1, 2), 'l')", { onTrace: (value, label) => seen.push([label, value]) }), [1, 2]);
    equal(seen, [["l", [1, 2]]]);
  },

  "limits"({ nimloth }) {
    equal(fails("XPDY0130", () => nimloth.xpath("count(1 to 100000)!(for $i in 1 to . return $i)", { maxSteps: 1000 })).category, "limit");
    equal(fails("XPDY0130", () => nimloth.parse("<a>".repeat(500) + "</a>".repeat(500), { maxSteps: 100 })).category, "limit");
    const f = "let $f := function($f, $n) { if ($n = 0) then 0 else 1 + $f($f, $n - 1) } return $f($f, $n)";
    equal(nimloth.xpath(f, { variables: { n: 100 } }), [100]);
    equal(fails("XPDY0130", () => nimloth.xpath(f, { variables: { n: 1000000 } })).category, "limit");
    equal(fails("NMLT0001", () => nimloth.xpath(`${"(".repeat(50000)}1${")".repeat(50000)}`)).category, "limit");
    fails("NMLT0005", () => nimloth.xpath("1", { maxSteps: -1 }));
    equal(nimloth.xpath("string-length(string-join((1 to 200000) ! 'abcde'))"), [1000000]);
    // Positions do not fit into the 32 bits of an address there.
    equal(nimloth.xpath("(1 to 5000000000)[5000000000], (1 to 5000000000)[705032705], (1 to 9)[4294967297]"), [5000000000, 705032705]);
  },

  "resources"({ nimloth }) {
    const files = { "urn:t": "one\ntwo", "urn:b": new Uint8Array([228]), "urn:d": nimloth.parse("<d/>"), "http://e/x.xml": "<x/>" };
    const resources = nimloth.resources({
      files,
      collections: { "": [files["urn:d"], 1], "urn:c": [files["urn:d"]] },
      environment: { HOME: "here" },
    });
    const value = (text, options = {}) => nimloth.xpath(text, { resources, ...options });
    equal(value("unparsed-text-lines('urn:t')"), ["one", "two"]);
    equal(value("unparsed-text('urn:b', 'iso-8859-1')"), ["ä"]);
    equal(value("name(doc('urn:d')/*)"), ["d"]);
    equal(value("doc('x.xml')/name(*)", { baseUri: "http://e/y" }), ["x"]);
    equal(value("count(collection()), count(collection('urn:c'))"), [2, 1]);
    equal(value("environment-variable('HOME'), available-environment-variables()"), ["here", "HOME"]);
    fails("FODC0002", () => value("doc('urn:none')"));
    fails("FODC0002", () => value("doc('file:///etc/passwd')"));
    equal(nimloth.xpath("available-environment-variables()"), []);
    resources.free();
    fails("NMLT0005", () => value("1"));
    fails("NMLT0005", () => nimloth.xpath("1", { resources: { file: {} } }));
    fails("NMLT0005", () => nimloth.xpath("1", { resources: { files: { a: 1 } } }));
  },

  "external entities"({ nimloth }) {
    const xml = `<!DOCTYPE a SYSTEM "a.dtd"><a>&e;</a>`;
    const files = { "http://e/a.dtd": "<!ELEMENT a (#PCDATA)><!ENTITY e 'from outside'>" };
    const uri = "http://e/a.xml";
    equal(nimloth.parse(xml, { uri, resources: { files, entities: true } }).text, "from outside");
    let unread;
    try {
      unread = nimloth.parse(xml, { uri, resources: { files } }).text;
    } catch (error) {
      unread = error.code;
    }
    equal(unread === "from outside", false);
    const partly = nimloth.parse(xml, { uri, skipUnknownEntities: true });
    equal([partly.text, partly.skippedEntities, nimloth.parse("<a/>").skippedEntities], ["", ["e"], []]);
    const lacking = { files: { [uri]: xml }, skipUnknownEntities: true };
    equal(nimloth.xpath("string(doc('http://e/a.xml'))", { resources: lacking }), [""]);
    fails("NMLT0004", () => nimloth.parse(xml, { resources: { files, entities: true }, uri: "http://other/" }));
    const result = nimloth.validateDtd(xml, { uri, resources: { files, entities: true } });
    equal([result.valid, result.document.text], [true, "from outside"]);
  },

  "inclusions"({ nimloth }) {
    const XI = `xmlns:xi="http://www.w3.org/2001/XInclude"`;
    const xml = `<a ${XI}><xi:include href="b.xml" xpointer="i"/><xi:include href="t" parse="text"><xi:fallback>-</xi:fallback></xi:include></a>`;
    const uri = "http://e/a.xml";
    const files = { [uri]: xml, "http://e/b.xml": `<b><c xml:id="i">1</c></b>`, "http://e/t": "2" };
    equal(nimloth.parse(xml, { uri, xinclude: true, resources: { files, entities: true } }).text, "12");
    equal(nimloth.parse(xml, { uri, resources: { files, entities: true } }).text, "-");
    equal(nimloth.xpath(`string(doc("${uri}"))`, { resources: { files, entities: true, xinclude: true } }), ["12"]);
    equal(nimloth.xpath(`string(doc("${uri}"))`, { resources: { files, entities: true } }), ["-"]);
    fails("NMLT0004", () => nimloth.parse(xml, { uri, xinclude: true, resources: { files } }));
    const base = (options) => {
      const c = nimloth.parse(xml, { uri, xinclude: true, resources: { files, entities: true }, ...options }).xpath("//c")[0];
      return [c.attribute("base", "http://www.w3.org/XML/1998/namespace"), c.baseUri];
    };
    equal([base(), base({ xincludeFixup: false })], [["http://e/b.xml", "http://e/b.xml"], [null, "http://e/b.xml"]]);
    fails("NMLT0009", () => nimloth.parse(`<xi:include ${XI}/>`, { xinclude: true }));
  },

  "document type definitions"({ nimloth }) {
    const dtd = "<!DOCTYPE a [<!ELEMENT a (b+)><!ELEMENT b EMPTY>]>";
    equal(nimloth.validateDtd(`${dtd}<a><b/></a>`).valid, true);
    const { valid, violations, document } = nimloth.validateDtd(`<?xml version="1.0" encoding="latin1"?>${dtd}\n<a>ä</a>`);
    equal([valid, violations.length > 0, violations[0].rule, violations[0].line], [false, true, "Element Valid", 2]);
    equal(document.text, "ä");
    equal(nimloth.validateDtd("<a/>", { maxViolations: 1 }).violations.length, 1);
  },

  "white space in element content"({ nimloth }) {
    const text = "<!DOCTYPE a [<!ELEMENT a (b)*><!ELEMENT b (#PCDATA)>]><a> <b> </b> </a>";
    equal(nimloth.xpath("string-length(.)", { context: nimloth.parse(text) }), [3]);
    equal(nimloth.xpath("string-length(.)", { context: nimloth.parse(text, { skipElementWhitespace: true }) }), [1]);
    const files = { "urn:d": text };
    equal(nimloth.xpath("string-length(doc('urn:d'))", { resources: { files } }), [3]);
    equal(nimloth.xpath("string-length(doc('urn:d'))", { resources: { files, skipElementWhitespace: true } }), [1]);
  },

  "schemas"({ nimloth }) {
    const schema = nimloth.compileSchema(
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
    equal(nimloth.xpath("'2020-01-01' cast as t", { schema }), [new Atomic("date", "2020-01-01")]);
    fails("NMLT0005", () => schema.validate(good.document.children[0]));
    fails("NMLT0006", () => nimloth.compileSchema(XSD(`<xs:element name="a" type="none"/>`)));
    equal(schema.warnings, []);
    const old = XSD(`<xs:complexType name="b"><xs:sequence><xs:any/></xs:sequence></xs:complexType>
      <xs:complexType name="c"><xs:complexContent><xs:restriction base="b"><xs:sequence>
        <xs:element name="x" type="xs:int"/></xs:sequence></xs:restriction></xs:complexContent></xs:complexType>`);
    fails("NMLT0006", () => nimloth.compileSchema(old));
    const tolerant = nimloth.compileSchema(old, { allowUndeclared: true });
    equal(tolerant.warnings.length, 1);
    equal(tolerant.validate("<e><x>1</x></e>", { rootType: "c" }).valid, true);
    fails("XPDY0130", () => schema.validate("<a><n>1</n></a>", { maxSteps: 2 }));
    fails("NMLT0005", () => nimloth.xpath("1", { schema: {} }));
  },

  "schemas in several documents"({ nimloth }) {
    const main = XSD(`<xs:include schemaLocation="types.xsd"/><xs:element name="a" type="t"/>`);
    const files = { "http://e/types.xsd": XSD(`<xs:simpleType name="t"><xs:restriction base="xs:int"/></xs:simpleType>`) };
    const schema = nimloth.compileSchema(main, { uri: "http://e/main.xsd", resources: { files } });
    equal([schema.validate("<a>1</a>").valid, schema.validate("<a>b</a>").valid], [true, false]);
    const other = nimloth.compileSchema([main.replace(/<xs:include[^>]*>/, ""), files["http://e/types.xsd"]]);
    equal(other.validate("<a>1</a>").valid, true);
    fails("NMLT0006", () => nimloth.compileSchema(main));
  },

  "schematron"({ nimloth }) {
    const SCH = (content, attributes = "") =>
      `<schema xmlns="http://purl.oclc.org/dsdl/schematron" queryBinding="xslt2" ${attributes}>${content}</schema>`;
    const rules = SCH(`<title>T</title><phase id="p"><active pattern="a"/></phase>
      <pattern id="a"><rule context="n" id="r"><assert id="i" test=". &lt; 5" role="error" diagnostics="d">
        <value-of select="."/> is <emph>too</emph> large</assert></rule></pattern>
      <pattern><rule context="a"><report test="n[2]" flag="x y">several</report></rule></pattern>
      <diagnostics><diagnostic id="d" xml:lang="de">zu groß</diagnostic></diagnostics>`);
    const schema = nimloth.compileSchematron(rules);
    equal([schema.title, schema.phase, schema.phases, schema.warnings], ["T", "#ALL", ["p"], []]);
    const report = schema.validate("<a>\n<n>7</n><n>1</n></a>");
    equal([report.valid, report.findings.length, report.firedRules, report.svrl], [false, 2, 3, null]);
    const { node, ...first } = report.findings[0];
    equal([node.name, node.text], ["n", "7"]);
    equal(first, {
      kind: "assert", id: "i", message: "7 is too large", location: "/Q{}a[1]/Q{}n[1]", line: 2, test: ". < 5",
      role: "error", flags: [], severity: null, pattern: "a",
      rule: { id: "r", context: "n", role: null, flags: [] },
      diagnostics: [{ id: "d", language: "de", text: "zu groß" }], properties: [],
    });
    equal([report.findings[1].kind, report.findings[1].flags], ["report", ["x", "y"]]);
    const some = nimloth.compileSchematron(rules, { phase: "p" });
    const good = some.validate(nimloth.parse("<a><n>1</n><n>2</n></a>"), { svrl: true });
    equal([some.phase, good.valid, good.svrl.children[0].children.map((c) => c.localName)], [
      "p", true, ["active-pattern", "fired-rule", "fired-rule"],
    ]);
    const files = { "http://e/p.sch": `<pattern xmlns="http://purl.oclc.org/dsdl/schematron"><rule context="a"><assert test="doc('http://e/d.xml')/d = @x"/></rule></pattern>` };
    const main = SCH(`<include href="p.sch"/>`);
    const several = nimloth.compileSchematron(main, { uri: "http://e/m.sch", resources: { files } });
    equal(several.validate("<a x='1'/>", { resources: { files: { "http://e/d.xml": "<d>1</d>" } } }).valid, true);
    fails("FODC0002", () => several.validate("<a x='1'/>"));
    fails("NMLT0004", () => nimloth.compileSchematron(main, { uri: "http://e/m.sch" }));
    const error = fails("NMLT0006", () => nimloth.compileSchematron(SCH("\n<pattern><rule/></pattern>"), { uri: "http://e/m.sch" }));
    equal([error.line, error.module], [2, "http://e/m.sch"]);
    fails("NMLT0005", () => nimloth.compileSchematron(rules, { phase: "q" }));
    fails("NMLT0005", () => schema.validate("<a/>", { other: 1 }));
    fails("XPDY0130", () => schema.validate("<a><n>1</n></a>", { maxSteps: 2 }));
    equal(nimloth.compileSchematron(SCH(`<pattern idd=""/>`)).warnings.length, 1);
    // A rule that does not apply because of an error can hide something.
    const contexts = nimloth.compileSchematron(SCH(`<pattern><rule context="n[. > 5]"><assert test="false()"/></rule></pattern>`));
    const hidden = contexts.validate("<a><n>x</n><n>y</n><n>1</n></a>");
    equal([hidden.valid, hidden.warnings.length, hidden.warnings[0].includes("[FORG0001]")], [true, 1, true]);
    equal([contexts.validate("<a><n>1</n></a>").warnings, report.warnings], [[], []]);
    schema.free();
    fails("NMLT0005", () => schema.validate("<a/>"));
  },

  "phases that depend on the document, and profiles"({ nimloth }) {
    const schema = nimloth.compileSchematron(
      `<schema xmlns="http://purl.oclc.org/dsdl/schematron" queryBinding="xslt2">
        <phase id="a" when="a"><active pattern="p"/></phase><phase id="b" when="b"><active pattern="p"/></phase>
        <pattern id="p"><rule context="a|b"><assert test="count(*) lt 2">x</assert></rule></pattern></schema>`,
      { phase: "#ANY" },
    );
    const phase = (source) => schema.validate(source).phase;
    equal([schema.phase, phase("<a/>"), phase("<b/>")], ["#ANY", "a", "b"]);
    fails("NMLT0005", () => phase("<c/>"));
    equal(schema.validate("<a/>").profile, null);
    const { profile } = schema.validate("<a/>", { profile: true });
    const test = profile.find(({ kind, text }) => kind === "expression" && text.includes("lt"));
    equal([test.text, test.calls, test.line, test.module], ["count(*) lt 2", 1, 3, null]);
    equal([test.ownTime >= 0, test.time >= test.ownTime, test.steps >= test.ownSteps], [true, true, true]);
    const sheet = XSL(`<xsl:template match="a"><xsl:value-of select="1 + count(b)"/></xsl:template>`);
    equal(nimloth.transform(sheet, "<a/>").profile, null);
    const kinds = nimloth.transform(sheet, "<a/>", { profile: true }).profile.map(({ kind }) => kind);
    equal(kinds.sort().join(), "expression,pattern,template");
  },

  "one report for a schema and rules"({ nimloth }) {
    const schema = nimloth.compileSchema(XSD(`<xs:element name="a"><xs:complexType><xs:sequence>
      <xs:element name="n" type="xs:int" maxOccurs="9"/></xs:sequence></xs:complexType></xs:element>`));
    const rules = nimloth.compileSchematron(`<schema xmlns="http://purl.oclc.org/dsdl/schematron" queryBinding="xslt2"><pattern>
      <rule context="n"><assert id="r" test="5 > .">large</assert><report test=". = 0" role="warning">zero</report></rule>
      </pattern></schema>`);
    const problems = (document, options) => {
      const report = nimloth.validate(document, { schema, rules, hints: " Warning", ...options });
      const list = report.problems.map((p) => [p.source, p.code, p.line, p.isHint, p.rules, p.finding !== null]);
      return [report.valid, report.conforms, list, report.reports.length];
    };
    equal(problems("<a>\n<n>1</n></a>"), [true, true, [], 1]);
    equal(problems("<a>\n<n>0</n></a>"), [true, true, [["rules", null, 2, true, 0, true]], 1]);
    equal(problems("<a>\n<n>7</n></a>"), [false, true, [["rules", "r", 2, false, 0, true]], 1]);
    const wrong = "<a>\n<n>7</n>\n<m/></a>";
    const violation = ["schema", "cvc-complex-type.2.4", 3, false, null, false];
    equal(problems(wrong), [false, false, [violation], 0]);
    equal(problems(nimloth.parse(wrong), { rulesAlways: true }), [
      false, false, [violation, ["rules", "r", 2, false, 0, true]], 1,
    ]);
    equal(problems(wrong, { schema: null, rules: [rules, rules] })[2].length, 2);
    equal(nimloth.validate(wrong, {}).valid, true);
    fails("NMLT0005", () => nimloth.validate("<a/>", { scheme: schema }));
    fails("NMLT0005", () => nimloth.validate("<a/>", { schema: rules }));
    fails("NMLT0003", () => nimloth.validate("<a", { schema }));
    for (const value of [1, true, () => 1, "x", [1]]) {
      const names = ["schema", "rules", "hints", "rulesAlways", "schemaOptions", "rulesOptions"];
      for (const name of names.filter((name) => !(name === "hints" && value === "x" || name === "rulesAlways" && value === true))) {
        fails("NMLT0005", () => nimloth.validate("<a><n>1</n></a>", { schema, rules, [name]: value }));
      }
    }
    const nothing = { hints: null, rulesAlways: null, schemaOptions: null, rulesOptions: null };
    equal(nimloth.validate("<a><n>1</n></a>", { schema, rules, ...nothing }).valid, true);
    equal(nimloth.validate("<a/>", { schema: null, rules: null }).valid, true);
    // Nobody else can free what is made for it: a caller still has the own document, and what the rules have found.
    const node = nimloth.parse("<a>\n<n>7</n></a>");
    const { findings } = nimloth.validate(node, { schema, rules }).reports[0];
    equal([node.children[0].name, findings[0].node.name], ["a", "n"]);
    const [finding] = nimloth.validate("<a>\n<n>7</n></a>", { schema, rules }).reports[0].findings;
    equal([finding.node.name, finding.node.text], ["n", "7"]);
  },

  "options of a wrong type"({ nimloth }) {
    for (const wrong of ["urn:p", 1, true, () => {}, ["p"]]) {
      fails("NMLT0005", () => nimloth.xpath("1", { namespaces: wrong }));
      fails("NMLT0005", () => nimloth.query("1", { namespaces: wrong }));
      for (const key of ["files", "collections", "environment"]) {
        fails("NMLT0005", () => nimloth.xpath("1", { resources: { [key]: wrong } }));
      }
    }
    equal(nimloth.xpath("1", { namespaces: null, resources: { files: undefined, environment: null } }), [1]);
  },

  "encodings of modules that are text"({ nimloth }) {
    for (const encoding of ["utf-16", "iso-8859-1"]) {
      const module = `xquery version "3.1" encoding "${encoding}"; module namespace m="m"; declare function m:f() { "ä" };`;
      const resources = { files: { "urn:file": module } };
      equal(nimloth.query('import module namespace m="m" at "urn:file"; m:f()', { resources }).text, "ä");
      const load = 'load-xquery-module("m", map { "location-hints": "urn:file" })?functions(xs:QName("m:f"))?0()';
      equal(nimloth.query(`declare namespace m="m"; ${load}`, { resources }).text, "ä");
    }
  },

  "transformations"({ nimloth }) {
    const sheet = nimloth.compileStylesheet(
      XSL(`<xsl:param name="p" select="0"/><xsl:output omit-xml-declaration="yes"/>
           <xsl:template match="/"><xsl:message>hello</xsl:message><o><xsl:value-of select="$p, //b"/></o></xsl:template>`),
    );
    const seen = [];
    const result = sheet.transform("<a><b>1</b></a>", { parameters: { p: 5 }, onMessage: ({ text }) => seen.push(text) });
    equal([result.text, String(result), seen], ["<o>5 1</o>", "<o>5 1</o>", ["hello"]]);
    equal([result.messages[0].text, result.messages[0].terminate, result.steps > 0], ["hello", false, true]);
    equal(result.principal.value[0].children[0].name, "o");
    equal(new TextDecoder().decode(result.principal.bytes), "<o>5 1</o>");
    equal(sheet.transform(nimloth.parse("<a/>")).text, "<o>0</o>");
    result.free();
    fails("NMLT0005", () => result.text);
    fails("XTMM9000", () => nimloth.transform(XSL(`<xsl:template match="/"><xsl:message terminate="yes">m</xsl:message></xsl:template>`), "<a/>"));
    const error = fails("XTSE0010", () => nimloth.compileStylesheet(XSL("\n<xsl:none/>"), { uri: "http://e/s.xsl" }));
    equal([error.line, error.module], [2, "http://e/s.xsl"]);
    // The line is that of the instruction, although the error has a place in the expression.
    const divided = XSL(`<xsl:template match="/">\n\n<xsl:value-of select="1 idiv count(/b)"/></xsl:template>`);
    const late = fails("FOAR0001", () => nimloth.transform(divided, "<a/>"));
    equal([late.line, late.column], [3, null]);
  },

  "options of calls that do everything at once"({ nimloth }) {
    const html = XSL(`<xsl:output method="html"/><xsl:template match="/">&#x9f;</xsl:template>`);
    fails("SERE0014", () => nimloth.transform(html, "<a/>", { htmlVersion: "4.01" }).text);
    const all = {
      parameters: {}, namespaces: {}, templateParameters: {}, tunnelParameters: {}, outputUri: "urn:o",
      htmlVersion: "5", buildTree: true, assertions: true, profile: true, allowEvaluate: false, maxSteps: 1e6,
      timezone: 0, now: new Date(0),
    };
    const sheet = XSL(`<xsl:template match="/"><a/></xsl:template>`);
    equal(nimloth.transform(sheet, "<a/>", all).text.endsWith("<a/>"), true);
  },

  "times of the host"({ nimloth }) {
    const now = (value, timezone = 0) =>
      nimloth.xpath("string(current-dateTime())", { now: value, timezone })[0];
    const year = (number) => new Date(Date.UTC(number, 0, 2));
    equal(
      [now(year(12345)), now(year(-43)), now(year(275000))],
      ["12345-01-02T00:00:00Z", "-0043-01-02T00:00:00Z", "275000-01-02T00:00:00Z"],
    );
    // The first moment of a Date has no local time west of Greenwich.
    equal(now(new Date(-8.64e15), -90).startsWith("-27182"), true);
    equal(
      [now(new Date(0), 60), now("2026-01-02T03:04:05", 60)],
      ["1970-01-01T01:00:00+01:00", "2026-01-02T03:04:05+01:00"],
    );
  },

  "strings as files have no encoding"({ nimloth }) {
    const text = `<?xml version="1.0" encoding="ISO-8859-1"?><a>ä</a>`;
    const resources = { files: { "urn:a": text, "urn:b": "ä€" } };
    equal(nimloth.xpath("string(doc('urn:a')), unparsed-text('urn:a')", { resources }), ["ä", text]);
    equal(nimloth.xpath("unparsed-text('urn:b', 'iso-8859-1')", { resources }), ["ä€"]);
  },

  async "handlers that throw do not keep results"({ module }) {
    const program = await Program.start(module);
    const sheet = new Nimloth(module, {}, program).compileStylesheet(
      XSL(`<xsl:template match="/"><xsl:message>m</xsl:message>
        <a><xsl:value-of select="string-join((1 to 100000) ! 'abcdefgh')"/></a></xsl:template>`),
    );
    const boom = new Error("boom");
    const onMessage = () => {
      throw boom;
    };
    const run = (times) => {
      for (let i = 0; i < times; i += 1) {
        let thrown = null;
        try {
          sheet.transform("<a/>", { onMessage });
        } catch (error) {
          thrown = error;
        }
        equal(thrown === boom, true);
      }
      return program.view().byteLength;
    };
    const small = run(5);
    equal(run(60) - small < 2 ** 22, true);
  },

  "choices of the host for stylesheets"({ nimloth }) {
    const raw = XSL(`<xsl:output method="html"/><xsl:template match="/">
      <xsl:text disable-output-escaping="yes">&lt;b></xsl:text>&lt;&#x9f;</xsl:template>`);
    equal(nimloth.transform(raw, "<a/>").text, "&lt;b&gt;&lt;&#x9F;");
    const sheet = nimloth.compileStylesheet(raw, { unescapedOutput: true });
    equal([sheet.warnings, sheet.transform("<a/>").text], [[], "<b>&lt;&#x9F;"]);
    fails("SERE0014", () => sheet.transform("<a/>", { htmlVersion: "4.01" }).text);
    const twice = XSL(`<xsl:mode streamable="yes"/><xsl:template match="/"><a b="{count(//a)}" c="{count(//b)}"/></xsl:template>`);
    equal(nimloth.transform(twice, "<a/>").text.endsWith(`<a b="1" c="0"/>`), true);
    fails("XTSE3430", () => nimloth.compileStylesheet(twice, { checkStreamability: true }));
    const feature = XSL(`<xsl:template match="/"><a b="{system-property('xsl:supports-streaming')}"/></xsl:template>`);
    const claims = (options) => nimloth.compileStylesheet(feature, options).transform("<a/>").text.match(/b="(\w+)"/)[1];
    equal([claims({}), claims({ checkStreamability: true })], ["no", "yes"]);
    const pack = (version) => `<xsl:package name="urn:p" package-version="${version}" version="3.0"
      xmlns:xsl="http://www.w3.org/1999/XSL/Transform"><xsl:template name="t" visibility="public">${version}</xsl:template></xsl:package>`;
    const uses = XSL(`<xsl:use-package name="urn:p"/><xsl:template match="/"><o><xsl:call-template name="t"/></o></xsl:template>`);
    const found = (options) => nimloth.compileStylesheet(uses, { packages: [pack("1.10"), pack("1.9")], ...options }).transform("<a/>").text;
    equal(found({}).endsWith("<o>1.10</o>"), true);
    equal(found({ lowestPackageVersions: true }).endsWith("<o>1.9</o>"), true);
    const french = { resources: { defaultLanguage: "fr-CA" } };
    equal(nimloth.xpath("default-language(), format-integer(21, 'w')", french), ["fr-CA", "vingt-et-un"]);
    fails("FORG0001", () => nimloth.xpath("1", { resources: { defaultLanguage: "?" } }));
  },

  "ways to start a transformation"({ nimloth }) {
    const sheet = XSL(
      `<xsl:template name="t"><xsl:param name="x"/><xsl:param name="y" tunnel="yes"/><t><xsl:value-of select="$x, $y"/></t></xsl:template>
       <xsl:template match="." mode="p:m"><m><xsl:value-of select="."/></m></xsl:template>
       <xsl:function name="p:f" visibility="public"><xsl:param name="a"/><xsl:param name="b"/><xsl:sequence select="$a + $b"/></xsl:function>
       <xsl:output omit-xml-declaration="yes"/>`,
      `xmlns:p="urn:p" exclude-result-prefixes="p"`,
    );
    const namespaces = { p: "urn:p" };
    const run = (options) => nimloth.transform(sheet, null, options);
    equal(run({ initialTemplate: "t", templateParameters: { x: 1 }, tunnelParameters: { y: 2 } }).text, "<t>1 2</t>");
    equal(run({ initialMode: "p:m", namespaces, selection: [1, 2] }).text, "<m>1</m><m>2</m>");
    const sum = run({ initialFunction: "Q{urn:p}f", arguments: [1, 2], buildTree: false });
    equal(sum.principal.value, [3]);
    fails("NMLT0005", () => run({ initialTemplate: "p:t" }));
    fails("XTDE0040", () => run({ initialTemplate: "none" }));
  },

  "stylesheets with several modules and results"({ nimloth }) {
    const sheet = XSL(
      `<xsl:import href="lib.xsl"/><xsl:param name="s" static="yes" select="1"/>
       <xsl:template match="/"><xsl:result-document href="two.xml"><two s="{$s}"/></xsl:result-document></xsl:template>`,
    );
    const files = { "http://e/lib.xsl": XSL(`<xsl:output omit-xml-declaration="yes"/>`) };
    const result = nimloth.transform(sheet, "<a/>", {
      uri: "http://e/main.xsl",
      resources: { files },
      staticParameters: { s: 7 },
      outputUri: "http://out/one.xml",
    });
    equal(result.principal, null);
    equal(result.text, "");
    equal(result.secondary.map(({ uri, text }) => [uri, text]), [["http://out/two.xml", `<two s="7"/>`]]);
    fails("XTSE0165", () => nimloth.compileStylesheet(sheet, { uri: "http://e/main.xsl" }));
  },

  "queries"({ nimloth }) {
    const query = nimloth.compileQuery(
      `import module namespace m = "urn:m"; declare variable $n external := 1;
       <r>{ for $i in 1 to $n order by $i descending return <i>{ m:twice($i), string(.) }</i> }</r>`,
      { modules: [{ namespace: "urn:m", text: `module namespace m = "urn:m"; declare function m:twice($x) { 2 * $x };` }] },
    );
    const doc = nimloth.parse("<a>c</a>");
    const result = query.execute(doc, { variables: { n: 2 } });
    equal([result.text, String(result)], ["<r><i>4 c</i><i>2 c</i></r>", "<r><i>4 c</i><i>2 c</i></r>"]);
    equal([result.value[0].children.length, result.steps > 0], [2, true]);
    equal(query.execute(doc).text, "<r><i>2 c</i></r>");
    fails("NMLT0005", () => query.execute(doc, { variables: { none: 1 } }));
    const json = nimloth.query(
      `declare namespace output = "http://www.w3.org/2010/xslt-xquery-serialization";
       declare option output:method "json"; map { "a": [1, 2] }`,
    );
    equal([json.text, json.bytes.length], [`{"a":[1,2]}`, 11]);
    const scope = { namespaces: { p: "urn:p" }, variables: { "p:v": 3 } };
    equal(nimloth.query("declare variable $p:v external; $p:v + 1", scope).value, [4]);
    equal(nimloth.compileQuery("$v", { variables: ["v"] }).execute(null, { variables: { v: 1 } }).value, [1]);
    fails("XQST0059", () => nimloth.query(`import module "urn:none"; 1`));
    const schemas = XSD(`<xs:element name="a" type="xs:int"/>`, `targetNamespace="urn:s"`);
    equal(nimloth.query(`import schema namespace s = "urn:s"; data(validate { <s:a>5</s:a> })`, { schemas }).value, [5]);
    equal(query.warnings, []);
    const odd = XSD(`<xs:simpleType name="t"><xs:restriction base="xs:int"><m:odd xmlns:m="urn:m"/></xs:restriction></xs:simpleType>`);
    const [warning] = nimloth.compileQuery("import schema ''; 1", { schemas: odd }).warnings;
    equal(warning.includes("the type t is not in the schema"), true);
  },

  "versions of XML"({ nimloth }) {
    const later = { xmlVersion: "1.1" };
    equal(nimloth.xpath("codepoints-to-string(7)", later), ["\u0007"]);
    equal(nimloth.xpath("string-to-codepoints(parse-json('\"\\u0001\"'))", later), [1]);
    fails("FOCH0001", () => nimloth.xpath("codepoints-to-string(7)", { xmlVersion: "1.0" }));
    fails("FOCH0001", () => nimloth.xpath("codepoints-to-string(7)"));
    fails("NMLT0005", () => nimloth.xpath("1", { xmlVersion: "1.2" }));
    fails("NMLT0005", () => nimloth.xpath("1", { xmlVersion: 1.1 }));
    const query = `declare namespace output = "http://www.w3.org/2010/xslt-xquery-serialization";
      declare option output:undeclare-prefixes "yes"; <a xmlns:p="u"><b xmlns:p="">&#x7;</b></a>`;
    equal(nimloth.query(query, later).text, `<a xmlns:p="u"><b xmlns:p="">&#x7;</b></a>`);
    equal(nimloth.query(new TextEncoder().encode("string-to-codepoints('\u0007\u0085')"), later).value, [7, 10]);
    fails("XQST0085", () => nimloth.query(query));
    const sheet = `<o xsl:version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
      <xsl:value-of select="string-to-codepoints(codepoints-to-string(7))"/></o>`;
    equal(nimloth.transform(sheet, "<a/>", later).text.includes("<o>7</o>"), true);
    fails("FOCH0001", () => nimloth.transform(sheet, "<a/>"));
  },

  "functions that run other programs"({ nimloth }) {
    const sheet = XSL(`<xsl:template match="/"><o/></xsl:template>`);
    const xslt = "transform(map { 'stylesheet-text': $s, 'source-node': . })?output ! name(*)";
    equal(nimloth.xpath(xslt, { context: nimloth.parse("<a/>"), variables: { s: sheet } }), ["o"]);
    const files = { "urn:loc": `module namespace m = "urn:m"; declare variable $m:v := 42;` };
    const module = "load-xquery-module('urn:m', map { 'location-hints': 'urn:loc' })?variables?*";
    equal(nimloth.xpath(module, { resources: { files } }), [42]);
  },

  "serialization"({ nimloth }) {
    const doc = nimloth.parse("<a><b/><c>x</c></a>");
    equal(nimloth.serialize(doc), "<a><b/><c>x</c></a>");
    equal(doc.serialize({ indent: true }).split("\n").map((line) => line.trim()), ["<a>", "<b/>", "<c>x</c>", "</a>"]);
    equal(nimloth.serialize({ a: new XdmArray([1, [], "x"]) }, { method: "json" }), `{"a":[1,null,"x"]}`);
    equal(nimloth.serialize([1, 2], { itemSeparator: "|" }), "1|2");
    equal(nimloth.serialize(doc, { omitXmlDeclaration: false, standalone: true }).includes(`standalone="yes"`), true);
    equal(nimloth.serialize([]), "");
    fails("SENR0001", () => nimloth.serialize(new Map()));
    fails("SEPM0016", () => nimloth.serialize(1, { method: "none" }));
  },

  "two instances do not share anything"({ nimloth, start }) {
    const other = start();
    const doc = nimloth.parse("<a/>");
    equal(fails("NMLT0005", () => other.xpath("$d", { variables: { d: doc } })).reason.includes("another instance"), true);
    equal(doc.isSameNode(other.parse("<a/>")), false);
    other.close();
    fails("NMLT0005", () => other.xpath("1"));
    equal(nimloth.xpath("1"), [1]);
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
    equal(["NMLT0001", "XPDY0130"].includes(error.code), true);
    equal(other.xpath("1 + 1"), [2]);
    if (error.code === "NMLT0001") {
      equal(fails("NMLT0005", () => doc.children).reason.includes("crash"), true);
      doc.free();
    }
    equal(other.parse("<b/>").children[0].name, "b");
    fails("NMLT0005", () => start({ stack: 1000 }));
  },

  "a crash in a handler"({ start }) {
    const other = start({ stack: 14 << 20 });
    const source = XSL(`<xsl:template match="/"><xsl:message>m</xsl:message><a/></xsl:template>`);
    const deep = "declare function local:f($n) { if ($n = 0) then 0 else 1 + local:f($n - 1) }; local:f(1000000)";
    for (const throws of [false, true]) {
      const kept = [];
      let crashed = false;
      const onMessage = () => {
        try {
          other.query(deep);
        } catch (error) {
          crashed = error.code === "NMLT0001";
        }
        for (let i = 0; i < 8; i += 1) kept.push(other.query(`'kept${i}'`));
        if (throws) throw new Error("boom");
      };
      let thrown = null;
      try {
        other.transform(source, "<a/>", { onMessage });
      } catch (error) {
        thrown = error;
      }
      if (throws) equal(thrown.message, "boom");
      else if (crashed) equal(thrown.reason.includes("crash"), true);
      other.xpath("1");
      equal(kept.map((result) => result.value[0]), kept.map((_, i) => `kept${i}`));
    }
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
    fails("NMLT0005", () => nodes[0].text);
    equal(doc.children.length, 1);
  },

  "validation leaves nothing behind"({ start }) {
    const other = start();
    const schema = other.compileSchema(XSD(`<xs:element name="a" type="xs:string"/>`));
    const rules = other.compileSchematron(`<schema xmlns="http://purl.oclc.org/dsdl/schematron" queryBinding="xslt2"><pattern>
      <rule context="a"><assert test="true()">a</assert></rule></pattern></schema>`);
    const document = `<a>${"x".repeat(8 << 20)}</a>`;
    const node = other.parse(document);
    // More than 4 GiB in all, and no garbage collector in between.
    for (let i = 0; i < 180; i += 1) {
      equal(other.validate(document, { schema, rules }).valid, true);
      equal(schema.validateStream(node).valid, true);
    }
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

  "options of resources hold for documents as text"({ nimloth }) {
    const files = { "http://e/t.txt": "hey", "http://e/n.xml": "<n>7</n>" };
    const entity = '<!DOCTYPE a [<!ENTITY e SYSTEM "http://e/t.txt">]><a>&e;</a>';
    const inclusion = '<a xmlns:xi="http://www.w3.org/2001/XInclude"><xi:include href="http://e/n.xml"/></a>';
    const unknown = '<!DOCTYPE a SYSTEM "http://e/none.dtd"><a>x&zz;</a>';
    const sheet = nimloth.compileStylesheet(`<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
      <xsl:template match="/"><xsl:value-of select="."/></xsl:template></xsl:stylesheet>`);
    const rules = nimloth.compileSchematron(`<schema xmlns="http://purl.oclc.org/dsdl/schematron"><pattern><rule context="/*">
      <assert test="false()"><value-of select="string(.)"/></assert></rule></pattern></schema>`);
    for (const [text, options, expected] of [
      [entity, { entities: true, files }, "hey"],
      [inclusion, { entities: true, xinclude: true, files }, "7"],
      [unknown, { skipUnknownEntities: true }, "x"],
    ]) {
      for (const resources of [options, nimloth.resources(options)]) {
        equal(sheet.transform(text, { resources }).text.replace(/^<\?.*\?>/, ""), expected);
        equal(rules.validate(text, { resources }).findings.map(({ message }) => message), [expected]);
      }
    }
    fails("NMLT0002", () => sheet.transform(entity, { resources: { files } }));
  },

  "wrong values for options"({ nimloth, module }) {
    const sheet = nimloth.compileStylesheet(`<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform"
      xmlns:f="urn:f"><xsl:function name="f:one" visibility="public"><xsl:sequence select="1"/></xsl:function>
      <xsl:template name="xsl:initial-template"/></xsl:stylesheet>`);
    fails("NMLT0005", () => nimloth.xpath("$v", { variables: { v: new Map([[null, "a"]]) } }));
    fails("NMLT0005", () => sheet.transform(null, { initialFunction: "Q{urn:f}one", arguments: 5 }));
    for (const key of ["onTrace", "onMessage", "onWarning"]) fails("NMLT0005", () => sheet.transform(null, { [key]: 5 }));
    fails("NMLT0005", () => nimloth.compileStylesheet("<a/>", { onWarning: 5 }));
    fails("NMLT0005", () => nimloth.compileSchema());
    fails("NMLT0005", () => new Nimloth(module, { stock: 1 }));
    const warnings = [];
    sheet.transform(null, { parameters: { nope: 1 }, onWarning: (text) => warnings.push(text) });
    equal(warnings, ["the stylesheet has no parameter nope"]);
  },

  "objects are not made by hand"({ nimloth }) {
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
      const doc = nimloth.parse("<a/>");
      doc[Symbol.dispose]();
      fails("NMLT0005", () => doc.text);
      const copy = '<xsl:mode on-no-match="shallow-copy" xmlns:xsl="http://www.w3.org/1999/XSL/Transform"/>';
      const sheet = `<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">${copy}</xsl:stylesheet>`;
      const result = nimloth.transform(sheet, "<a>b</a>");
      const { principal } = result;
      equal(principal.text.endsWith("<a>b</a>"), true);
      result[Symbol.dispose]();
      fails("NMLT0005", () => principal.text);
      fails("NMLT0005", () => principal.value);
    }
  },

  ...functionTests({ equal, fails }),
  ...streamTests({ equal, fails }),
};

/**
 * Runs all tests.
 * @param {WebAssembly.Module} module
 * @param {(line: string) => void} say
 * @param {() => Promise<void>} [collect] collects garbage
 * @returns {Promise<number>} how many tests failed
 */
export async function run(module, say, collect) {
  const nimloth = new Nimloth(module, {}, await Program.start(module));
  const start = (options) => new Nimloth(module, options);
  let failed = 0;
  for (const [name, test] of Object.entries(tests)) {
    try {
      await test({ nimloth, start, collect, module });
      say(`ok      ${name}`);
    } catch (error) {
      failed += 1;
      say(`FAILED  ${name}\n     ${error.stack ?? error}`);
    }
  }
  say(failed === 0 ? `all ${Object.keys(tests).length} tests passed` : `${failed} tests failed`);
  return failed;
}
