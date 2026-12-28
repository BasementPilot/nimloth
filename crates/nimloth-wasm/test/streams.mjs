// The tests of `stream` and `streamAsync`, for suite.mjs.

import * as api from "../js/nimloth.js";
import { Program } from "../js/wasi.js";

const XSL = (body) =>
  `<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">${body}</xsl:stylesheet>`;
/** Copies everything but `x`, while it is read. */
const COPY = XSL(`<xsl:output omit-xml-declaration="yes"/><xsl:mode streamable="yes" on-no-match="shallow-copy"/>
  <xsl:template match="x"/>`);

const encode = (text) => new TextEncoder().encode(text);

function* pieces(bytes, size) {
  for (let at = 0; at < bytes.length; at += size) yield bytes.slice(at, at + size);
}

/** An option `output`, and the results as URI, text and what became of them. */
function collector() {
  const results = [];
  const output = (uri) => {
    const result = [uri, "", "open"];
    const decoder = new TextDecoder();
    results.push(result);
    return {
      write: (piece) => void (result[1] += decoder.decode(piece, { stream: true })),
      close: () => void (result[2] = "closed"),
      abort: () => void (result[2] = "aborted"),
    };
  };
  return { output, results };
}

export const streamTests = ({ equal, fails }) => {
  const failsLater = async (code, work) => {
    const outcome = await work.then(() => null, (error) => ({ error }));
    return fails(code, () => {
      if (outcome !== null) throw outcome.error;
    });
  };

  return {
    "streams"({ nimloth }) {
      const sheet = nimloth.compileStylesheet(COPY);
      const source = `<?xml version="1.0"?><a><x/>ä€😀<b c="1"/></a>`;
      const expected = `<a>ä€😀<b c="1"/></a>`;
      const text = encode(source);
      for (const size of [1, 2, 3, 7, 1000]) {
        const { output, results } = collector();
        const result = sheet.stream(pieces(text, size), { output });
        equal([results, result.streamedDocuments, result.steps > 0], [[[null, expected, "closed"]], 1, true]);
      }
      const copy = text.slice();
      const ways = [
        source,
        text,
        copy.buffer,
        [copy.subarray(0, 30), new Uint8Array(0), new DataView(copy.buffer, 30)],
        new Set([text]),
        () => text,
        () => pieces(text, 9),
        nimloth.parse(text),
      ];
      for (const way of ways) {
        const { output, results } = collector();
        const { streamedDocuments } = sheet.stream(way, { output });
        equal([streamedDocuments, results], [way instanceof api.Node ? 0 : 1, [[null, expected, "closed"]]]);
      }
      // Bytes are encoded as the document says, and a string is not encoded any more.
      const latin = `<?xml version="1.0" encoding="ISO-8859-1"?><a>ä</a>`;
      for (const way of [latin, [Uint8Array.from(latin, (c) => c.charCodeAt(0))]]) {
        const { output, results } = collector();
        sheet.stream(way, { output });
        equal(results[0][1], "<a>ä</a>");
      }
      // Just a function for the pieces, and a piece larger than what is passed on at once.
      let length = 0;
      const large = encode(`<a>${"0123456789".repeat(300000)}</a>`);
      sheet.stream([large], { output: () => (piece) => void (length += piece.length) });
      equal(length, large.length);
      // What is not declared to be streamable is read into memory, with the same result.
      const other = nimloth.compileStylesheet(XSL(`<xsl:output method="text"/><xsl:template match="/">{//b/@c}</xsl:template>`)
        .replace("<xsl:stylesheet", `<xsl:stylesheet expand-text="yes"`));
      const { output, results } = collector();
      equal([other.stream([text], { output }).streamedDocuments, results], [0, [[null, "1", "closed"]]]);
    },

    "streams with several documents and results"({ nimloth }) {
      const sheet = nimloth.compileStylesheet(XSL(`<xsl:output omit-xml-declaration="yes"/>
        <xsl:param name="p"/>
        <xsl:template name="xsl:initial-template">
          <o p="{$p}"><xsl:source-document href="a.xml" streamable="yes"><xsl:for-each select="a/b">
            <xsl:result-document href="{@n}.xml"><xsl:copy-of select="."/></xsl:result-document></xsl:for-each></xsl:source-document>
          <xsl:value-of select="doc('b.xml')"/></o></xsl:template>`), { uri: "http://e/s.xsl" });
      const { output, results } = collector();
      const result = sheet.stream(null, {
        parameters: { p: 5 },
        outputUri: "http://o/main.xml",
        streams: { "http://e/a.xml": [encode("<a><b n='1'/><b n='2'>x</b></a>")], "http://e/b.xml": "<b>y</b>" },
        output,
      });
      equal(result.streamedDocuments, 1);
      equal(results.sort(), [
        ["http://o/1.xml", `<b n="1"/>`, "closed"],
        ["http://o/2.xml", `<b n="2">x</b>`, "closed"],
        ["http://o/main.xml", `<o p="5">y</o>`, "closed"],
      ]);
      // Branches that need the same content, from something that can be read again and something that cannot.
      const fork = nimloth.compileStylesheet(XSL(`<xsl:mode streamable="yes"/><xsl:output omit-xml-declaration="yes"/>
        <xsl:template match="/"><o><xsl:fork><xsl:sequence><s><xsl:value-of select="sum(a/b)"/></s></xsl:sequence>
        <xsl:sequence><xsl:copy-of select="a/b[@n = 3]"/></xsl:sequence></xsl:fork></o></xsl:template>`));
      const bytes = encode("<a><b>1</b><b>2</b><b n='3'>3</b></a>");
      for (const way of [[bytes], pieces(bytes, 5), () => pieces(bytes, 5)]) {
        const { output, results } = collector();
        equal([fork.stream(way, { output }).streamedDocuments, results[0][1]], [1, "<o><s>6</s><b n=\"3\">3</b></o>"]);
      }
      // The rest of a document that nobody needs.
      const first = nimloth.compileStylesheet(XSL(`<xsl:mode streamable="yes"/><xsl:output method="text"/>
        <xsl:template match="/"><xsl:value-of select="head(a/b)"/></xsl:template>`));
      let given = 0;
      let left = 0;
      const endless = (function* () {
        try {
          yield encode("<a>");
          for (;;) {
            given += 1;
            yield encode(`<b>${given}</b>`.padEnd(10000));
          }
        } finally {
          left += 1;
        }
      })();
      const one = collector();
      first.stream(endless, { output: one.output });
      equal([one.results[0][1], left, given < 100], ["1", 1, true]);
    },

    "streams that fail"({ nimloth }) {
      const sheet = nimloth.compileStylesheet(COPY);
      const bytes = encode(`<a>${"<b/>".repeat(50000)}</a>`);
      const { output } = collector();
      // Half of a surrogate pair cannot be passed on to the module.
      const boom = new Error("boom \ud800");
      // The source.
      const broken = (function* () {
        yield bytes.subarray(0, 150000);
        throw boom;
      })();
      const seen = collector();
      equal(fails("FODC0002", () => sheet.stream(broken, { output: seen.output })).cause === boom, true);
      equal(seen.results.map(([, , state]) => state), ["aborted"]);
      // The program can catch that. A later error has nothing to do with it.
      const catching = nimloth.compileStylesheet(`<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform"
        xmlns:xs="http://www.w3.org/2001/XMLSchema"><xsl:template match="/"><r><xsl:try><xsl:sequence select="doc('urn:bad')"/>
        <xsl:catch select="'caught'"/></xsl:try><xsl:value-of select="1 idiv xs:integer(count(/*/*))"/></r></xsl:template></xsl:stylesheet>`);
      const streams = { "urn:bad": () => { throw boom; } };
      const caught = collector();
      catching.stream("<a><b/></a>", { output: caught.output, streams });
      equal(caught.results[0][1].includes("caught"), true);
      equal(fails("FOAR0001", () => catching.stream("<a/>", { output: collector().output, streams })).cause, undefined);
      // Whatever its text is.
      for (const text of ["", "e", "division by zero"]) {
        const odd = { "urn:bad": () => { throw new Error(text); } };
        equal(fails("FOAR0001", () => catching.stream("<a/>", { output: collector().output, streams: odd })).cause, undefined);
      }
      const silent = new Error("");
      const source = (function* () { throw silent; })();
      equal(fails("FODC0002", () => sheet.stream(source, { output: collector().output })).cause === silent, true);
      // What is not well-formed ends the reading and the result.
      let left = 0;
      const bad = collector();
      const malformed = (function* () {
        try {
          yield bytes.subarray(0, 100000);
          yield encode("</none>");
          for (;;) yield bytes;
        } finally {
          left += 1;
        }
      })();
      equal(fails("NMLT0003", () => sheet.stream(malformed, { output: bad.output })).cause, undefined);
      equal([left, bad.results[0][2]], [1, "aborted"]);
      // The result.
      const full = () => {
        throw boom;
      };
      for (const place of [full, () => full, () => ({ write() {}, close: full })]) {
        equal(fails("NMLT0004", () => sheet.stream([bytes], { output: place })).cause === boom, true);
      }
      // What makes no sense.
      for (const source of [5, {}, ["<a/>"], () => "<a/>", () => 5, [5]]) {
        fails("NMLT0005", () => sheet.stream(source, { output }));
      }
      for (const place of [undefined, {}, () => undefined, () => ({}), () => ({ write() {}, end() {} })]) {
        fails("NMLT0005", () => sheet.stream([bytes], { output: place }));
      }
      fails("NMLT0005", () => sheet.stream([bytes]));
      for (const source of [(async function* () {})(), () => Promise.reject(boom), new Blob([bytes])]) {
        equal(fails("NMLT0005", () => sheet.stream(source, { output })).message.includes("streamAsync"), true);
      }
      const later = { output: () => () => Promise.reject(boom) };
      equal(fails("NMLT0005", () => sheet.stream([bytes], later)).message.includes("streamAsync"), true);
      fails("NMLT0005", () => sheet.stream([bytes], { output, unknown: 1 }));
      fails("NMLT0005", () => sheet.stream([bytes], { output, streams: 5 }));
      fails("NMLT0005", () => sheet.stream([bytes], { output, sourceUri: "urn:a", streams: { "urn:a": "<a/>" } }));
      // It counts more than a file with the same URI.
      const files = { "urn:a": "<file/>" };
      const chunks = [];
      sheet.stream([encode("<pieces/>")], { output: () => (piece) => chunks.push(...piece), sourceUri: "urn:a", resources: { files } });
      equal(new TextDecoder().decode(new Uint8Array(chunks)).includes("pieces"), true);
      fails("XPDY0130", () => sheet.stream([bytes], { output, maxSteps: 10 }));
      // The instance is busy in between, and afterwards it is not.
      const used = nimloth.parse("<a/>");
      let asked = 0;
      const nested = () => {
        equal(fails("NMLT0005", () => nimloth.xpath("1")).message.includes("busy"), true);
        used.free();
        asked += 1;
        return () => {};
      };
      sheet.stream([bytes], { output: nested });
      equal([asked, nimloth.xpath("1 + 1")], [1, [2]]);
      fails("NMLT0005", () => used.text);
    },

    async "streams that take their time"({ nimloth, start }) {
      const sheet = nimloth.compileStylesheet(COPY);
      const bytes = encode(`<a>${"<b>text</b>".repeat(20000)}</a>`);
      const expected = new TextDecoder().decode(bytes);
      const { output } = collector();
      if (!api.canStreamAsync) {
        await failsLater("NMLT0002", sheet.streamAsync([bytes], { output }));
        return;
      }
      const later = (value) => new Promise((resolve) => setTimeout(() => resolve(value), 1));
      async function* slowly() {
        for (const piece of pieces(bytes, 50000)) yield await later(piece);
      }
      const readable = () => new Blob([bytes]).stream();
      const onlyReader = () => {
        const reader = readable().getReader();
        return { getReader: () => reader };
      };
      const ways = [expected, [bytes], slowly(), slowly, readable(), new Blob([bytes]), onlyReader(), () => later(readable())];
      for (const way of ways) {
        const { output, results } = collector();
        const slow = async (uri) => {
          const sink = output(await later(uri));
          return { ...sink, write: async (piece) => sink.write(await later(piece)) };
        };
        equal((await sheet.streamAsync(way, { output: slow })).streamedDocuments, 1);
        equal([results[0][1] === expected, results[0][2]], [true, "closed"]);
      }
      const { output: web, results } = collector();
      await sheet.streamAsync(readable(), { output: (uri) => new WritableStream(web(uri)) });
      equal([results[0][1] === expected, results[0][2]], [true, "closed"]);
      // Failures.
      const boom = new Error("boom");
      const broken = new ReadableStream({ pull: (c) => c.error(boom) });
      equal((await failsLater("FODC0002", sheet.streamAsync(broken, { output }))).cause === boom, true);
      const full = () => new WritableStream({ write: () => Promise.reject(boom) });
      equal((await failsLater("NMLT0004", sheet.streamAsync([bytes], { output: full }))).cause === boom, true);
      let cancelled = 0;
      const bad = new ReadableStream({ pull: (c) => c.enqueue(encode("</a>")), cancel: () => void (cancelled += 1) });
      await failsLater("NMLT0003", sheet.streamAsync(bad, { output }));
      equal(cancelled, 1);
      await failsLater("NMLT0005", sheet.streamAsync([bytes], { output, unknown: 1 }));
      // Nothing else in the meantime, but other instances are free.
      const other = start().compileStylesheet(COPY);
      const [one, two] = [collector(), collector()];
      const both = [sheet.streamAsync(slowly, { output: one.output }), other.streamAsync(slowly, { output: two.output })];
      equal(fails("NMLT0005", () => nimloth.xpath("1")).message.includes("busy"), true);
      await failsLater("NMLT0005", sheet.streamAsync([bytes], { output }));
      await Promise.all(both);
      equal([one.results[0][1] === expected, two.results[0][1] === expected], [true, true]);
      // Recursion that has no end is an error there as well.
      const deep = nimloth.compileStylesheet(XSL(`<xsl:template match="/"><xsl:call-template name="t"/></xsl:template>
        <xsl:template name="t"><a><xsl:call-template name="t"/></a></xsl:template>`));
      await failsLater("XPDY0130", deep.streamAsync([bytes], { output }));
      // Closing the instance does not disturb what is running.
      const closed = start();
      const last = collector();
      const running = closed.compileStylesheet(COPY).streamAsync(slowly, { output: last.output });
      closed.close();
      await running;
      equal([last.results[0][1] === expected, last.results[0][2]], [true, "closed"]);
      fails("NMLT0005", () => closed.xpath("1"));
      equal(nimloth.xpath("1 + 1"), [2]);
    },

    async "validation of streams"({ nimloth, module }) {
      const XSD = `<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"><xs:element name="a"><xs:complexType><xs:sequence>
        <xs:element name="n" type="xs:int" maxOccurs="unbounded"/></xs:sequence></xs:complexType></xs:element></xs:schema>`;
      const schema = nimloth.compileSchema(XSD);
      const bad = encode("<a>\n<n>1</n>\n<n>x</n>\n<m/></a>");
      const codes = ({ valid, violations }) => [valid, violations.map(({ rule, line }) => [rule, line])];
      const expected = [false, [["cvc-datatype-valid", 3], ["cvc-complex-type.2.4", 4]]];
      equal(codes(schema.validate(bad)), expected);
      for (const way of [bad, "<a>\n<n>1</n>\n<n>x</n>\n<m/></a>", [bad], pieces(bad, 3), () => pieces(bad, 7), nimloth.parse(bad)]) {
        equal(codes(schema.validateStream(way)), expected);
      }
      equal(codes(schema.validateStream([bad], { maxViolations: 1 })), [false, [["cvc-datatype-valid", 3]]]);
      equal(schema.validateStream([encode("<a><n>1</n></a>")]), { valid: true, violations: [] });
      // Views of any kind are one piece, although they can be iterated over.
      const view = new Uint16Array(encode("<a><n>1</n></a> ").slice().buffer);
      for (const way of [view, new DataView(view.buffer), view.buffer, () => view, [view]]) {
        equal(schema.validateStream(way), { valid: true, violations: [] });
      }
      fails("NMLT0003", () => schema.validateStream([encode("<a><n>1</n>")]));
      fails("NMLT0005", () => schema.validateStream(7));
      fails("NMLT0005", () => schema.validateStream([bad], { other: 1 }));
      fails("XPDY0130", () => schema.validateStream([bad], { maxSteps: 2 }));
      const boom = new Error("boom");
      const thrown = fails("FODC0002", () => schema.validateStream({ [Symbol.iterator]: () => ({ next: () => { throw boom; } }) }));
      equal(thrown.cause === boom, true);
      if (api.canStreamAsync) {
        equal(codes(await schema.validateStreamAsync(new Blob([bad]))), expected);
        await failsLater("NMLT0003", schema.validateStreamAsync(new Blob(["<a>"])));
      } else {
        await failsLater("NMLT0002", schema.validateStreamAsync(new Blob([bad])));
      }
      // A large document does not stay in memory.
      const program = await Program.start(module);
      const other = new api.Nimloth(module, {}, program).compileSchema(XSD);
      const piece = encode("<n>12345</n>\n".repeat(5000));
      const run = (count) => {
        const source = (function* () {
          yield encode("<a>");
          for (let i = 0; i < count; i += 1) yield piece;
          yield encode("</a>");
        })();
        equal(other.validateStream(source).valid, true);
        return program.view().byteLength;
      };
      const small = run(5);
      equal(run(80) - small < 2 ** 20, true);
    },

    async "streams do not stay in memory"({ module }) {
      const program = await Program.start(module);
      const sheet = new api.Nimloth(module, {}, program).compileStylesheet(COPY);
      const piece = encode(`<b c="1">some text</b>`.repeat(3000));
      const run = async (count, way) => {
        let length = 0;
        let most = 0;
        const source = (function* () {
          yield encode("<a>");
          for (let i = 0; i < count; i += 1) yield piece;
          yield encode("</a>");
        })();
        const write = (bytes) => {
          length += bytes.length;
          most = Math.max(most, bytes.length);
        };
        await sheet[way](source, { output: () => write });
        equal([length, most < 2 ** 18], [count * piece.length + 7, true]);
        return program.view().byteLength;
      };
      for (const way of api.canStreamAsync ? ["stream", "streamAsync"] : ["stream"]) {
        const small = await run(10, way);
        // 5 MB more.
        equal([(await run(90, way)) - small < 2 ** 20, small < 2 ** 26], [true, true]);
      }
    },
  };
};
