// The tests of functions that JavaScript answers, for suite.mjs.

import * as api from "../js/nimloth.js";

const { Atomic, Node, NimlothError, XdmArray } = api;

const XSL = (body) =>
  `<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform" xmlns:my="urn:my"
    xmlns:xs="http://www.w3.org/2001/XMLSchema" expand-text="yes" exclude-result-prefixes="#all">
    <xsl:output omit-xml-declaration="yes"/>${body}</xsl:stylesheet>`;
const START = (body) => XSL(`<xsl:template name="xsl:initial-template">${body}</xsl:template>`);
const namespaces = { my: "urn:my" };

export const functionTests = ({ equal, fails }) => {
  const thrownBy = (work) => {
    try {
      work();
    } catch (error) {
      return error;
    }
    throw new Error("there was no error");
  };

  return {
    "functions: values there and back"({ nimloth }) {
      const seen = [];
      const same = (parameter, result, expression, call) =>
        nimloth.xpath(expression, {
          namespaces,
          functions: {
            "my:f": { parameters: [parameter], result, call: call ?? ((value) => (seen.push(value), value)) },
          },
        });
      equal(same("xs:string", "xs:string", "my:f('ä😀')"), ["ä😀"]);
      equal(same("xs:integer*", "xs:integer*", "my:f(1 to 3), my:f(())"), [1, 2, 3]);
      equal(same("xs:string?", "xs:string?", "my:f(())"), []);
      equal(seen, ["ä😀", [1, 2, 3], [], null]);
      seen.length = 0;
      equal(same("item()", "item()", "my:f([1, (2, 3)]), my:f(map { 'a': (1, 2) })"), [
        new XdmArray([[1], [2, 3]]),
        new Map([["a", [1, 2]]]),
      ]);
      equal(seen[0] instanceof XdmArray, true);
      // Strings and numbers get the declared type.
      equal(same("item()*", "xs:date", "my:f(1)", () => "2026-12-19"), [new Atomic("date", "2026-12-19")]);
      equal(same("item()*", "xs:decimal", "my:f(1) * 3", () => 0.1), [new Atomic("decimal", "0.3")]);
      equal(same("item()*", "xs:double", "my:f(1) instance of xs:double", () => 1), [true]);
      equal(same("item()*", "xs:decimal+", "my:f(1)", () => ["1.50", 2]), [
        new Atomic("decimal", "1.5"),
        new Atomic("decimal", "2"),
      ]);
      equal(same("item()*", "item()*", "my:f(1) instance of xs:string", () => "2026-12-19"), [true]);
      fails("XPTY0004", () => same("item()*", "xs:integer", "my:f(1)", () => 1.5));
      fails("FORG0001", () => same("item()*", "xs:date", "my:f(1)", () => "soon"));
      fails("XPTY0004", () => same("item()*", "xs:string", "my:f(1)", () => null));
      fails("XPTY0004", () => same("item()*", "xs:string", "my:f(1)", () => true));
      // Nodes are atomized if the parameter says so; as such they cannot come.
      equal(same("xs:integer", "xs:integer", "my:f(parse-xml('<a>4</a>')/a)"), [4]);
      fails("NMLT0002", () => same("node()", "item()", "my:f(parse-xml('<a/>'))"));
      fails("NMLT0002", () => same("item()*", "item()", "my:f([1, true#0])"));
      // But they can be a result.
      const document = nimloth.parse("<a><b>1</b></a>");
      const [node] = same("xs:string", "node()", "my:f('x')/a/b", () => document);
      equal([node instanceof Node, node.text], [true, "1"]);
      document.free();
      equal(node.text, "1");
    },

    "functions: in all languages"({ nimloth }) {
      const calls = [];
      const functions = {
        "my:get": {
          parameters: ["xs:string"],
          result: "xs:string",
          call: (key) => {
            calls.push(key);
            return `<${key}>`;
          },
        },
        "Q{urn:my}two": [
          { parameters: ["xs:integer"], result: "xs:integer", call: (a) => 2 * a },
          { parameters: ["xs:integer", "xs:integer"], result: "xs:integer", call: (a, b) => a * b },
        ],
      };
      const options = { namespaces, functions };
      equal(nimloth.xpath("my:get('a'), my:two(4), my:two(4, 5)", options), ["<a>", 8, 20]);
      equal(nimloth.query("for $i in 1 to 2 return my:get(string(my:two($i)))", options).value, ["<2>", "<4>"]);
      const external = `declare function my:get($s as xs:string) as xs:string external; <a>{my:get("q")}</a>`;
      equal(nimloth.query(external, options).text, "<a>&lt;q&gt;</a>");
      const sheet = START(`<a b="{my:get('s')}">{my:two(3)}</a>`);
      equal(nimloth.transform(sheet, null, options).text, `<a b="&lt;s&gt;">6</a>`);
      equal(calls, ["a", "2", "4", "q", "s"]);

      const rules = `<schema xmlns="http://purl.oclc.org/dsdl/schematron" queryBinding="xslt3"><ns prefix="my" uri="urn:my"/>
        <pattern><rule context="item"><assert test="my:known(@code)">unknown <value-of select="@code"/></assert></rule>
        </pattern></schema>`;
      const schema = nimloth.compileSchematron(rules, {
        namespaces,
        functions: new Map([["my:known", { parameters: ["xs:string"], result: "xs:boolean" }]]),
      });
      const check = (codes) =>
        schema
          .validate(`<r><item code="A"/><item code="B"/></r>`, { functions: { "my:known": (code) => codes.includes(code) } })
          .findings.map(({ message }) => message);
      equal([check(["A"]), check(["A", "B"])], [["unknown B"], []]);
      fails("XPDY0002", () => schema.validate(`<r><item code="A"/></r>`));
    },

    "functions: each run has its own"({ nimloth }) {
      const functions = { "my:who": { result: "xs:string", call: () => "default" } };
      const expression = nimloth.compileXPath("my:who()", { namespaces, functions });
      const who = (name) => ({ functions: { "my:who": () => name } });
      equal(expression.evaluate(null, who("x")), ["x"]);
      equal(expression.evaluate(null, who("y")), ["y"]);
      equal(expression.evaluate(), ["default"]);
      equal(expression.evaluate(null, { functions: new Map([["Q{urn:my}who", () => "z"]]) }), ["z"]);

      const plain = { namespaces, functions: { "my:who": {} } };
      const query = nimloth.compileQuery("my:who()", plain);
      equal(query.execute(null, who(["a", 1])).value, ["a", 1]);
      equal(fails("XPDY0002", () => query.execute()).message.includes("Q{urn:my}who"), true);
      const sheet = nimloth.compileStylesheet(START("{my:who()}"), plain);
      equal([sheet.transform(null, who("1")).text, sheet.transform(null, who("2")).text], ["1", "2"]);

      fails("NMLT0005", () => query.execute(null, { functions: { "my:whom": () => 1 } }));
      fails("NMLT0005", () => query.execute(null, { functions: { "my:who": "x" } }));
      fails("NMLT0005", () => nimloth.compileXPath("1").evaluate(null, who("x")));
    },

    "functions: declarations are checked"({ nimloth }) {
      const compile = (functions, text = "1") => nimloth.compileXPath(text, { namespaces, functions });
      for (const functions of [
        [],
        "f",
        { "my:f": null },
        { "my:f": () => 1 },
        { "my:f": { parameters: "xs:string" } },
        { "my:f": { result: 1 } },
        { "my:f": { call: 1 } },
        { "my:f": { returns: "xs:string" } },
        { f: {} },
        { "other:f": {} },
        { "my:f": [{}, {}] },
      ]) {
        fails("NMLT0005", () => compile(functions));
      }
      fails("XPST0051", () => compile({ "my:f": { result: "xs:strin" } }));
      fails("XPST0017", () => compile({ "my:f": {} }, "my:f(1)"));
      fails("XPST0017", () => compile(undefined, "my:f()"));
    },

    "functions: errors come out as they were"({ nimloth }) {
      const boom = new RangeError("no\u0000 data \ud800");
      const throwing = (error) => ({
        namespaces,
        functions: { "my:fail": { call: () => { throw error; } } },
      });
      for (const run of [
        () => nimloth.xpath("my:fail()", throwing(boom)),
        () => nimloth.query("declare variable $v := my:fail(); <a>{$v}</a>", throwing(boom)),
        () => nimloth.transform(START("<a>{my:fail()}</a>"), null, throwing(boom)),
      ]) {
        const error = fails("FOER0000", run);
        equal([error.cause === boom, error.reason], [true, "no\ufffd data \ufffd"]);
      }
      // Whatever was thrown, and which of them if there were several.
      equal(fails("FOER0000", () => nimloth.xpath("my:fail()", throwing("text"))).cause, "text");
      equal(thrownBy(() => nimloth.xpath("my:fail()", throwing(undefined))).code, "FOER0000");
      // Values that have no text, or fail when they are asked for it.
      const silent = Object.create(null);
      const failing = { toString() { throw new Error("no text"); } };
      const strange = new Error();
      Object.defineProperty(strange, "message", { get() { throw new Error("no message"); } });
      for (const value of [silent, failing, strange, Symbol("s"), null, 0, ""]) {
        equal(fails("FOER0000", () => nimloth.xpath("my:fail()", throwing(value))).cause === value, true);
        equal(nimloth.xpath("1 + 1"), [2]);
      }
      let count = 0;
      const functions = { "my:fail": { call: () => { throw new Error(`number ${(count += 1)}`); } } };
      const twice = "try { my:fail() } catch * { $err:description, my:fail() }";
      equal(fails("FOER0000", () => nimloth.query(twice, { namespaces, functions })).cause.message, "number 2");
      equal(nimloth.query("try { my:fail() } catch * { $err:code }", { namespaces, functions }).value[0].type, "QName");

      // An error of Nimloth keeps its code.
      const own = thrownBy(() => nimloth.xpath("error(QName('urn:e', 'own'), 'mine')"));
      const query = "try { my:fail() } catch Q{urn:e}own { $err:description }";
      equal(nimloth.query(query, throwing(own)).value, ["mine"]);
      const error = fails("own", () => nimloth.xpath("my:fail()", throwing(own)));
      equal([error.namespace, error.reason, error.cause === own], ["urn:e", "mine", true]);

      // The instance is busy, and afterwards it is not.
      const nested = { "my:nested": { call: () => nimloth.xpath("1") } };
      const busy = fails("NMLT0005", () => nimloth.xpath("my:nested()", { namespaces, functions: nested }));
      equal(busy.cause instanceof NimlothError, true);
      equal(nimloth.xpath("1 + 1"), [2]);
      // Values that cannot be converted.
      for (const value of [Symbol("x"), () => 1]) {
        thrownBy(() => nimloth.xpath("my:f()", { namespaces, functions: { "my:f": { call: () => value } } }));
      }
      equal(nimloth.xpath("1 + 1"), [2]);
    },

    "functions: items that leave a program"({ nimloth }) {
      const functions = { "my:get": { parameters: ["xs:string"], result: "xs:string", call: (s) => `(${s})` } };
      const [item] = nimloth.query("my:get#1", { namespaces, functions }).value;
      const calling = nimloth.compileXPath("$f('x')", { variables: ["f"] });
      // Its program has ended, and with it those who answer.
      fails("XPDY0002", () => calling.evaluate(null, { variables: { f: item } }));
      equal(nimloth.query("let $f := my:get#1 return ('a', 'b') ! $f(.)", { namespaces, functions }).value, ["(a)", "(b)"]);
    },

    async "functions: while documents are streamed"({ nimloth }) {
      const sheet = nimloth.compileStylesheet(
        XSL(`<xsl:mode streamable="yes"/><xsl:template match="/"><r><xsl:for-each select="a/b"><c>{my:get(.)}</c>
          </xsl:for-each></r></xsl:template>`),
        { namespaces, functions: { "my:get": { parameters: ["xs:string"], result: "xs:string" } }, checkStreamability: true },
      );
      const bytes = new TextEncoder().encode("<a><b>1</b><b>2</b></a>");
      const pieces = () => [...bytes].map((byte) => Uint8Array.of(byte));
      let text = "";
      const decoder = new TextDecoder();
      const output = () => (piece) => void (text += decoder.decode(piece, { stream: true }));
      const result = sheet.stream(pieces(), { output, functions: { "my:get": (s) => `${s}!` } });
      equal([text, result.streamedDocuments], ["<r><c>1!</c><c>2!</c></r>", 1]);

      const boom = new Error("gone");
      const failing = { output, functions: { "my:get": () => { throw boom; } } };
      equal(fails("FOER0000", () => sheet.stream(pieces(), failing)).cause === boom, true);
      const later = { output, functions: { "my:get": async (s) => `${s}?` } };
      fails("NMLT0005", () => sheet.transform("<a><b>1</b></a>", { functions: later.functions }));
      fails("NMLT0005", () => sheet.stream(pieces(), later));
      if (!api.canStreamAsync) return;
      text = "";
      await sheet.streamAsync(pieces(), later);
      equal(text, "<r><c>1?</c><c>2?</c></r>");
      const rejected = { output, functions: { "my:get": () => Promise.reject(boom) } };
      const error = await sheet.streamAsync(pieces(), rejected).then(() => null, (e) => e);
      equal([error?.code, error?.cause === boom], ["FOER0000", true]);
      equal(nimloth.xpath("1 + 1"), [2]);
    },
  };
};
