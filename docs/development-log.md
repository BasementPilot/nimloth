# Development before 0.1.0

What changed until the first release, the newest first. Changes between releases are in
[CHANGELOG.md](../CHANGELOG.md).

### Added (open source)

- Functions written in Rust can be called from expressions: `XPathBuilder::function`.
- A [user guide](guide.md), and examples for XML Schema, XSLT, XQuery, streaming, functions in Rust and input that is
  not trusted, in `crates/nimloth/examples`.
- Policies for security, contributions and stability.
- All public types implement `Debug`, and the documentation says when the functions of `nimloth` fail.
- Every crate has a README, keywords and the licenses of the data in it, and can be packaged on its own.

### Changed (options)

- `ParseOptions`, `OutputParams`, `EvaluationLimits` and `ValidationOptions` are `#[non_exhaustive]`, so that new options are
  no breaking changes. Instead of `ParseOptions { max_depth: 100, ..Default::default() }` write
  `ParseOptions::default().max_depth(100)`. Fields can still be read and assigned.
- `ErrorCategory`, `NimlothCode`, `Method`, `RootMode`, `ComponentKind` and `Violation` are `#[non_exhaustive]` too: a `match`
  needs a `_` arm.

### Fixed (file URIs)

- The URIs of documents from files have no `.` and `..` on all systems. On Linux and macOS,
  `document-uri` gave `file:///a/../b.xml` for the path `/a/../b.xml`, which is not the URI that a reference to the same file has.

### Changed (joins)

- Indexes for many more joins (ADR 0029): FLWOR expressions with `order by`, `group by`, `let` before `where` or several
  conditions, predicates with `and`, and nodes in variables (`$customers[@id = $order/@customer]`). Also `for $x at $p`,
  `allowing empty` and declared types, conditions with the context item in `for` and `some`, and nodes with many parents
  (`/shop/region/customer[@id = $x]`). These took time in proportion to the product of both sides.
- The same for keys that are typed or cast (`xs:date($r/@day) = $d`), and for `<`, `<=`, `>` and `>=`, also with two bounds
  (`$r/@from <= $d and $r/@to > $d`). Keys may be of several types, such as those of a union.
- The same for keys in variables (`let $id := $c/@id where $id = $o/@customer`), keys computed with functions and operators
  (`concat($c/@a, '|', $c/@b)`, `$c/@id/string()`), two conditions with `or`, `every … satisfies not(…)`,
  `(path)[@id = $x]`, `item[@id = $x][1]`, inputs with `|` and `,`, and sequences of atomic values.
- Operands that are the same for every item, as in `/r/a[@n = /r/b/@n]` and `/r/a[@n = max(/r/a/@n)]`, are evaluated once and not
  for every item.
- `nimloth-fuzz -- joins` compares random joins with and without indexes.

### Fixed (joins)

- An index no longer evaluates values that call functions of the program where an earlier `where` or another operand of
  `and` would prevent that, which could end in endless recursion.

### Added (streaming)

- XSLT: documents larger than the memory. Streamable modes, `xsl:source-document` and `xsl:merge` process
  documents while they are read, if these come from a file or from `Resources::add_reader`
  (ADR 0031). `Transformation::source_uri` does that for the principal source, and
  `Outcome::streamed_documents` says whether it happened.
- `Transformation::write_results` and `result_part_size`: results are written while they are constructed, with
  all methods, also with indentation and a document type declaration. For `json`, so are the maps and arrays of
  `xsl:map` and of constructors in expressions. `PartWriter` and `ItemWriter` of `nimloth-xml` do that for
  documents and sequences, and `PartSink` of `nimloth-xpath` receives values in parts.
- Branches of `xsl:fork` and entries of maps that need the same content of a streamed document share one pass through it.
  Where that is not possible, such as for results that are too large to wait, large content is read
  again instead of being kept in memory (`Transformation::remembered_part_size`). For input that
  can be read once only there is `Resources::add_reader_once`.
- Validation while a document is read: `validation` and `type` of `xsl:source-document` and `xsl:merge-source`
  no longer need it in memory. `Schema::validate_source` of `nimloth-xsd` does that for any `NodeSource`.
- `system-property('xsl:supports-streaming')` is `yes` with `StylesheetBuilder::check_streamability`, or as
  `claim_streaming` says, and `fn:transform` accepts `supports-streaming` in `requested-properties`.
- Documents in UTF-32 and encodings with several bytes for a character are also decoded while they are read.
- `last()` only lets the instruction wait for all items where it is used, not every one in the stylesheet.
- `nimloth xslt --stream` does both for a file or standard input.
- `DocumentReader` and `StreamedDocument`: documents as nodes that are read when they are needed.
- `nimloth-fuzz -- streaming` compares streamed transformations with those in memory.
- An error in a document that is streamed, such as one in its syntax, is not caught by an `xsl:try` within the
  instruction that reads it, but by one around it (XSLT §18.1).

### Changed (indentation)

- The serializer decides about the indentation of an element by the first 256 KiB of its content. If text comes only
  after that, the children before it are indented and those after it are not.

### Added (check of streamability)

- `StylesheetBuilder::check_streamability`, `--check-streamability` and `checkStreamability`: the
  error `XTSE3430` for what a stylesheet declares to be streamable and is not by the rules of XSLT 3.0
  §19 (ADR 0030). The check is off by default: without it, such documents are read into memory.

### Fixed (overriding components of packages)

- `XTSE3070` if an overriding function has another `streamability` than the original, or if an attribute
  set that is not streamable overrides a streamable one.

### Added (schemas written for XSD 1.0, white space)
- `SchemaBuilder::allow_undeclared` with `Schema::warnings`, `--allow-undeclared` and
  `allowUndeclared`: restrictions can declare what the base type allows only through a strict
  wildcard, as in XSD 1.0.
- `ParseOptions::skip_element_whitespace`, `Resources::set_skip_element_whitespace`,
  `--skip-whitespace` and `skipElementWhitespace`: no text nodes for white space in elements that
  can only contain elements by their DTD.

### Fixed (review of the conformance suites)
- XSLT: maps, functions, attributes and namespaces in a result that becomes a tree are the error
  `SENR0001` instead of `XTDE0450` and `XTDE0420`.
- XSLT: with forwards-compatible behaviour, an unknown instruction without `xsl:fallback` is the static
  error `XTSE0010`, also where it is not evaluated. Elements of XSLT 3.0 that are no instructions
  can have a fallback there.
- XML Schema: errors for simple types that are defined by themselves name the rules for simple types,
  and the one for schemas that redefine each other says so.
- XML Schema: a content model near the end of the step limit could be checked with fewer steps than it
  needs. Now the limit is the error.

### Changed (large inputs)

- Work that grew with the square of the input and no longer does (ADR 0028, 0029): `=` and `some` with
  a long sequence, predicates such as `[@id = $x]` and joins of `for` with `where`, recursion with
  `tail` or `$s[position() > 1]`, `subsequence`, `array:append` and `array:put`, `substring` of
  ASCII text, `count(preceding-sibling::a)`, and patterns with positions such as `a[last()]`.
- These, and calls of declared functions, take fewer steps of `EvaluationLimits::max_steps`.
- `XdmArray::members` returns `Members`, an iterator, instead of a slice; `Sequence::slice` is new.

### Changed (assertions of stylesheets)

- `xsl:assert` is ignored unless the host asks for it, as XSLT 3.0 §23.2 demands:
  `Transformation::assertions(true)`, `--assertions` in the command line (in place of
  `--no-assertions`), `assertions: true` in JavaScript. `fn:transform` already did so.

### Added (rules of XSLT 3.0 and XQuery 3.1)

- Tables with examples for the rules that say "must": `tests/rules.rs` of `nimloth-xslt` and
  `nimloth-xquery`.

### Fixed (rules of XSLT 3.0)

- Two `xsl:on-empty` in one sequence constructor are an error (`XTSE0010`), and so are tunnel
  parameters for `xsl:next-iteration` and `xsl:evaluate` (`XTSE0020`).

### Fixed (error codes of the specifications)
- Serialization: `doctype-system` with both kinds of quotation marks and `doctype-public` with
  characters that public identifiers cannot have are the error `SEPM0016`; they gave text that
  is not XML.
- XSLT: `input-type-annotations` is also compared for modules without declarations, with shadow
  attributes and with the `xsl:package` element (`XTSE0265`).
- XSLT: fragment identifiers in `document()` and `xsl:source-document` can be pointers with
  `element()` or be escaped; those with a wrong syntax are `XTDE1160` instead of nothing.
- XSLT: undeclared prefixes in names computed for `xsl:result-document` are `XTDE0290`.
- XQuery: schema imports that define the same component twice are `XQST0035`.

### Added (pointers)
- `nimloth_xml::find_by_pointer`, `nimloth_xdm::uri::percent_decode`.

### Added (XInclude)
- XInclude 1.1: documents can include others, parts of them and texts, from the resolver of the
  host. `ParseOptions::xinclude` and `xinclude_fixup`, `Resources::set_xinclude` for documents
  that programs read, `--xinclude` and `--no-fixup` on the command line, `xinclude` and
  `xincludeFixup` in JavaScript. Wrong inclusions are the error `NMLT0009`.

### Added (choices of the host)
- `ParseOptions::skip_unknown_entities`, `--skip-entities`, `skipUnknownEntities`: references to
  entities that are not known are left out instead of being an error, and
  `Document::skipped_entities` names them.
- `StylesheetBuilder::allow_unescaped_output`, `--unescaped`, `unescapedOutput`:
  `disable-output-escaping` has an effect.
- `Resources::set_default_language`, `--language`, `defaultLanguage`: the language of
  `fn:default-language` and of numbers, names and sorting without one, also with a region.
- `Transformation::default_html_version`, `--html-version`, `htmlVersion`, and
  `StylesheetBuilder::prefer_lowest_package_versions`, `lowestPackageVersions`.

### Changed (recursion)
- Functions of XQuery and named templates of XSLT that call another one or themselves as the last
  thing they do take no stack. More than 10 million such calls in a row are an error.
- Calls need less stack. `nimloth-wasm` has 576 KiB by default, which is enough for 200 to 350
  nested calls and safe with the stacks that engines have.

### Changed (Unicode)
- Case mappings are those of Unicode 18.0 instead of those of the Rust standard library.
- Characters are alphanumeric in pictures and number formats by their general category, as F&O and
  XSLT say: circled letters and combining vowels are separators.
- Ideographic numbers (`一`) are positional.

### Fixed (choices of the host)
- The `xhtml` method writes the `meta` element with the content type also into a `head` of the
  XHTML namespace before HTML 5.

### Added (XML 1.1)
- The version of XML that expressions, queries and stylesheets follow can be chosen:
  `xml_version` of the builders with `XmlVersion`, `--xml-version` on the command line,
  `xmlVersion` in JavaScript. With XML 1.1 strings can have control characters, queries
  also end lines at U+0085 and U+2028, and `xmlns:p=""` undeclares a prefix. XML 1.0 stays
  the default.

### Changed (API)
- `NimlothCode::InvalidInclusion` is new.
- `nimloth::xquery::decode`, `nimloth_functions::decode_text` and
  `nimloth_xpath::lexer::tokenize` need the version of XML.

### Fixed
- `xml-to-json` finds duplicate keys if they are the same only once their escapes for
  control characters are read, such as `\b` and `\u0008`.

### Changed (conformance)
- `xslt-runner -- --streaming` runs only the tests for streaming, with a report and known
  reasons of its own. `qt3-runner` runs those for DTDs and for years before year 1.

### Added (WebAssembly)
- `nimloth-wasm`: a WebAssembly module and an API for JavaScript with XPath, XML Schema, XSLT,
  XQuery and validation against DTDs, for browsers, Node.js, Deno and Bun.
- `nimloth_xdm::stack::on_this_stack` for hosts without threads.
- The test suites and the fuzzer run as WebAssembly (`tools/wasm`).

### Changed (WebAssembly)
- Where addresses have 32 bits, sequences have 10,000,000 items and strings 256 MiB at most
  by default, as larger ones would end the program.
- The message for recursion that needs too much stack says so, instead of naming the
  limit of the depth.

### Fixed (found with WebAssembly)
- Schema documents whose URI has `.` or `..`, such as `a/../b.xsd`, are the same as those
  without: a schema that others include again is no longer reported as defined twice.
- `nimloth` reports an error if it cannot start a thread, instead of ending silently.

### Added (XQuery)
- XQuery 3.1: `nimloth::xquery` with `Query` and `Execution`, and the command
  `nimloth xquery`. All of the language with modules, schema awareness, windows,
  grouping and serialization options; only the Static Typing Feature is missing.
- `fn:load-xquery-module`, if the host sets `Resources::set_module_loader`. The
  command line tool does.
- `qt3-runner -- --xquery` for the XQuery part of the QT3 suite, and queries in the
  fuzzer.

### Changed (maps)
- `map:put` and `map:remove` share the entries with the old map instead of copying
  them, so building large maps step by step no longer takes quadratic time.

### Fixed (found with XQuery)
- Infinity and integers beyond the range of `xs:double` are different keys in maps.
- `cast as` and `castable as` with a name that is no simple type in scope raise
  `XQST0052` instead of `XPST0051`.
- The method `html` does not escape what `script` and `style` contain in descendants,
  knows more boolean attributes, and ignores the case in `suppress-indentation`.
- Steps of validations within stylesheets count in full.

### Added (XSLT)
- XSLT 3.0: `nimloth::xslt` with `Stylesheet` and `Transformation`, and the command
  `nimloth xslt`. All of the language including packages, schema awareness,
  `xsl:evaluate` and accumulators; streaming stylesheets run in memory.
- `fn:transform`, if the host sets `Resources::set_transformer`. `nimloth xpath` does.
- `xslt-runner` for the W3C XSLT 3.0 test suite, and stylesheets in the fuzzer.
- Importing the XML namespace needs no schema document any more.
- `fn:format-integer` knows more numbering sequences, such as circled numbers.

### Fixed (found with XSLT)
- A schema that declares the built-in types itself, such as the schema for schema
  documents, no longer replaces those of other schemas.
- Simple content that comments or processing instructions divide keeps its parts in
  typed trees.
- English number words have "and" in lower case in titles, and after hundreds.

### Added (languages)
- `fn:format-integer`, `fn:format-date`, `fn:format-dateTime` and
  `fn:format-time` support Danish, Dutch, Norwegian (Bokmål and Nynorsk), Polish,
  Portuguese (Brazil and Portugal) and Swedish.

### Added (encodings)
- Documents, entities and `fn:unparsed-text` can be in UTF-32, ISO-8859-2 to 16,
  windows-874, windows-1250 to 1258, KOI8-R, KOI8-U, TIS-620 and the code pages
  437, 850, 852 and 866.
- The same for Shift_JIS, EUC-JP, ISO-2022-JP, EUC-KR, GBK, GB18030 and Big5.

### Changed (default values of schemas)
- A defaulted `xs:QName` or `xs:NOTATION` value whose prefix or default namespace
  means something else in the document gets another prefix, instead of raising
  `NMLT0002`.

### Fixed (document type declarations)
- What follows the end of a declaration or the start of a conditional section in a
  parameter entity is read, instead of raising `NMLT0002`.

### Changed (validation)
- Violations of identity constraints and assertions are also listed for
  documents with other violations, unless they could be consequences of them.

### Added (serialization)
- `normalization-form` with the value `fully-normalized` (`SERE0012` if a text or
  a name begins with a composing character).

### Fixed (serialization parameters)
- Unicode normalization applies to the characters of texts and attribute values
  before they are escaped, no longer to the whole output. That could destroy
  markup, as with U+0338 after `>`, or bring an unescaped `<` into it.
- Replacements of `use-character-maps` are not normalized, and URI attributes that
  are escaped, namespace declarations and the generated `meta` are not mapped.
- The method `adaptive` passes the parameters on to the methods that write nodes
  and strings. They were ignored.

### Changed (evaluation)
- `some`, `every`, `head`, `exists`, `empty` and predicates such as `[1]` stop at
  the first items that decide them, also for `for`, `!`, filters and ranges.
  `(1 to 3000000000)[5]` no longer raises `XPDY0130`.

### Added (validation against DTDs)
- `Document::validate_dtd`, `validate_file_dtd` and `validate_dtd_within` check a
  document against its document type definition, with all validity constraints of
  XML 1.0, and `nimloth validate --dtd` does so on the command line.

### Fixed (encodings)
- `encoding` in a processing instruction such as `<?xml-model ...?>` at the start
  of a document no longer counts as its encoding, and the one in an XML
  declaration of more than 256 bytes is no longer ignored.

### Added (calendars)
- `fn:format-date` and `fn:format-dateTime` support the calendars `AH` (Islamic),
  `AM` (Jewish), `BE` (Buddhist), `CE`, `EE` (Ethiopian), `JE` (Japanese), `OS`
  (Julian), `SE` (India) and `SH` (Iran), with names from the Unicode CLDR 49.

### Added (XML 1.1)
- Documents with `version='1.1'` follow the rules of XML 1.1 and Namespaces in
  XML 1.1: controls as character references, the line ends U+0085 and U+2028,
  and undeclared prefixes (`xmlns:p=""`). Entities can have their own version.

### Fixed (serialization)
- `SERE0006` for characters that the version of XML does not allow, and
  `SERE0014` for controls with HTML before version 5.
- Undeclared prefixes are only written with `undeclare-prefixes`.

### Added (full normalization)
- `normalize-unicode` with the form `FULLY-NORMALIZED`.

### Added (namespace axis)
- The axis `namespace::` and the abbreviated step `namespace-node()`.
- `Node::axis_within`. `Node::identity` has a third part, which is not 0 for
  namespace nodes.

### Fixed (schemas)
- `cos-ct-extends.1.5` is checked for every content model: also if the first type
  of the derivation has wildcards or open content.

### Added (languages)
- UCA collations honour `lang`, with the rules of the Unicode CLDR 49 for about
  100 languages and other kinds of order such as `de-u-co-phonebk`, and `reorder`.
  Strings under `lang=sv` and the like now sort differently than before, when the
  language was ignored. With `fallback=no`, `FOCH0002` is raised only for what
  the CLDR does not know.
- `fn:format-integer`, `fn:format-date`, `fn:format-dateTime` and
  `fn:format-time` support German, French, Italian and Spanish besides English:
  names, number words and ordinals of the Unicode CLDR 49.
- Forms of words: `format-integer(2, 'w;o(-er)', 'de')` is `zweiter`, and
  `o(%spellout-ordinal-feminine)` names a rule set of the CLDR.

### Added (schemas and expressions)
- `Schema::annotations` and `annotations_of`: the annotations of a schema with
  the components they belong to.
- `SchemaBuilder::located_by` and `nimloth validate --use-locations` use the
  schema documents that `xsi:schemaLocation` in a document names. Without them
  these locations have no effect, as before.
- `XPathBuilder::context_item` declares the type of the context item. Paths that
  start from an atomic value, a map or an array are then errors when compiling.
- The option `liberal` of `fn:parse-json`, `fn:json-doc` and `fn:json-to-xml`
  accepts comments, a comma after the last member, strings in single quotes and
  keys without quotes.

### Added (limits)
- A step limit and cancellation also for parsing documents
  (`ParseOptions::max_steps`, `cancellation`), compiling expressions
  (`XPathBuilder`) and loading schemas (`SchemaBuilder`). `parse_within`,
  `compile_within` and `build_within` share a `WorkBudget` with other work.
- `--max-steps` of the command line applies to each of these steps as well.
- `fn:doc`, `fn:collection`, `fn:parse-xml` and `fn:parse-xml-fragment` parse
  with the steps of the evaluation.

### Added (output)
- `serialize_to_bytes` and `OutputParams::encode`: output in the requested
  encoding, with `byte_order_mark`. `nimloth xpath` has `--encoding` and `--bom`.
- `Evaluation::trace`: a handler for the output of `fn:trace`. The command line
  writes it to standard error.

### Changed
- General categories, blocks and normalization follow Unicode 18.0 instead of
  15.0 (`\p{..}` in regular expressions and schemas, `fn:normalize-unicode`,
  digits in pictures).
- `Resources::collection` takes a `WorkBudget`.
- `ParseOptions` and `OutputParams` have new fields.

### Fixed (security)
- Default values of attributes are limited: a document of 2 MB could need
  hundreds of gigabytes of memory.
- Loading a schema with many complex types, or one type with many attributes,
  took quadratic time.

### Fixed
- Which element or declaration an error in a schema names no longer differs
  from run to run.

### Fixed (serialization)
- The `xhtml` and `html` methods write elements in the XHTML, SVG and MathML
  namespaces without prefixes for HTML 5, which is the default version.
- `version` no longer counts as the HTML version of the `xhtml` method.
- Which elements are always empty depends on the HTML version; before HTML 5,
  the `html` method writes elements in the XHTML namespace as XML.

### Fixed (XML Schema)
- An extension that adds back an element which a restriction removed must be
  compatible with it in all properties, not only in its type
  (`cos-ct-extends.1.5`).
- Defaulted `xs:QName` and `xs:NOTATION` values get a declaration for their
  prefix instead of an error, if the document does not use the prefix otherwise.
- Default values of empty elements with mixed content appear in the typed
  document.

### Added (project)
- Licenses: MIT or Apache-2.0, with the notices for Unicode and W3C data in
  THIRD-PARTY.md.
- Continuous integration on GitHub; `qt3-runner` fails if a test fails.

### Added (time zones)
- The `$place` argument of `fn:format-dateTime`, `fn:format-date` and
  `fn:format-time`: names of IANA time zones (database 2026f) adjust the value,
  and `[ZN]` gives names such as `CEST`, also for country codes.

### Fixed (time zones)
- Timezones are padded to the minimum width of their marker.

### Changed (collations)
- UCA collations follow the Unicode Collation Algorithm with the Default
  Unicode Collation Element Table 18.0 instead of an approximation.
  `maxVariable` is honoured, and `fallback=no` is accepted if all parameters
  are supported. Values of `fn:collation-key` changed.
- `fn:sort` and `array:sort` under collations compute every key once.
- `$items[$i]` takes constant instead of linear time.

### Fixed (collations)
- A decimal predicate that only rounds to an integer (`b[1.0000000000000000001]`)
  selects nothing.

### Added (external entities)
- External general entities, external DTD subsets and external parameter
  entities, loaded through `ParseOptions::resolver`; still never loaded
  without one. `FileResolver` reads files below one directory.
- Parameter entities and conditional sections in DTDs.
- `Document::from_file_with`, `Resources::set_entity_resolver`,
  `SchemaBuilder::allow_file_access_with`, and `--entities DIR` for
  `nimloth xpath` and `nimloth validate`.
- `tools/xml-runner` runs the W3C XML conformance test suite.
- Nodes from external entities have the URI of the entity as base URI
  (`Node::entity_base_uri`).

### Changed (external entities)
- `ResourceResolver::load` gets the resolved URI and the public identifier
  and can decline an entity. The trait was not used before.

### Fixed (external entities)
- The syntax of element and notation declarations, public identifiers and
  encoding names in DTDs and XML declarations is checked.
- A declared encoding that contradicts the byte order mark is an error, and
  only the first byte order mark is removed.
- `fn:collection` no longer reports unsupported features and exceeded limits
  in documents as `FODC0002`.
- The number of steps of an evaluation no longer depends on whether a regular
  expression was used before.

### Added (step limit and cancellation)
- `EvaluationLimits::max_steps` and `ValidationOptions::max_steps` bound the
  work of evaluations and validations (`err:XPDY0130`); unlimited by default.
- `CancellationToken` stops them from another thread (`nmlt:NMLT0008`), with
  `Evaluation::cancellation` and `ValidationOptions::cancellation`.
- `WorkBudget` and `Evaluation::evaluate_within` for several evaluations that
  share a budget.
- `--max-steps N` for `nimloth xpath` and `nimloth validate`.

### Fixed (step limit and cancellation)
- Exceeded evaluation limits have the category `Limit`. An assertion of a
  schema that exceeded one counted as not satisfied; now validity is
  undecided and an error is reported.
- Arrays that contain the same array many times no longer take unlimited
  memory when atomized, flattened or serialized as `adaptive`.
- Compiling an expression no longer runs long constant computations.
- Validating documents with many namespace declarations or many elements with
  identity constraints takes linear time.

### Added (milestone 9: XML Schema 1.1)
- New crate `nimloth-xsd`; `nimloth::Schema` reads schemas (`parse`,
  `from_file`, `builder`) and validates documents (`validate`, `assess`).
- `nimloth validate --schema XSD FILE...` and `nimloth xpath --schema XSD`.
- `XPathBuilder::schema`: user-defined types, `schema-element()`,
  `schema-attribute()`, typed values of validated documents, and
  `json-to-xml` with `validate`.
- Error codes `NMLT0006` (schema not valid) and `NMLT0007` (document not
  valid).
- The type `xs:numeric`.
- Importing the namespace of XML Schema makes the elements and types of schema
  documents available, for schemas that refer to them.
- `tools/xsd-runner` runs the W3C XML Schema test suite.

### Fixed
- Regular expressions: an unescaped hyphen cannot start or end a range
  (`[--a]`, `[a--]`), and a hyphen before `-[` is literal.
- `castable as` raises the errors of atomizing its operand.
- `element-with-id` returns the parent of an element whose content is an ID,
  and `id` that element itself.

### Security (milestone 8)
- docs/security.md: threat model, limits, and what is left to the host.
- `file:` URIs with a host or a network/device path are rejected.
- One step budget for all matches of a regular expression in a string;
  smaller memory use of its memo.
- Width modifiers in date pictures are limited to 1,000,000.
- No quadratic time for elements with many attributes or declarations,
  long pictures, zeros in decimals, and substring search under collations.
- Repeated `//` steps over nested elements no longer visit nodes once per
  combination of ancestors.

### Changed (milestone 8)
- Messages use `fn:name` instead of `Q{uri}name` for standard functions;
  JSON and XML errors in strings say where in the string they are.

### Fixed (specification review of milestone 6)
- `format-number`: only the selected sub-picture's percent or per-mille
  sign scales doubles and floats (`0%;(0.0)` scaled negative values too).
- Serialization: NEL, LINE SEPARATOR and control characters are written as
  references; CDATA sections and encodings; `SEPM0004`, `SEPM0009`,
  `SERE0008`, `SERE0015`, `SESU0013`; `xml:space` and nested
  `suppress-indentation`; HTML boolean attributes, `escape-uri-attributes`,
  replacement of existing Content-Type `meta` elements, no whitespace next
  to inline elements.
- Regular expressions: `$` in multi-line mode does not match after a final
  newline; case variants follow the definition of F&O §5.6.2 exactly.
- `unparsed-text`: an explicit encoding wins over a byte order mark;
  `FOUT1200` when an assumed encoding fails.
- `xml-to-json` rejects keys on array members and text next to the root.
- `load-xquery-module` has its specified signature again.
- `unparsed-text-lines` checks the sequence length limit.

### Added
- The facade exports `serialize_sequence`, `OutputParams` and `Method`.

### Performance (milestone 8)
- `exists`, `empty`, `boolean`, `not` and conditions over paths of axis
  steps stop at the first node (5.6 ms → 3 µs on the benchmark library).
- Leading `[position() op N]` predicates slice the axis lazily.

### Added (milestone 6)
- Regular expressions: `matches`, `replace`, `tokenize`, `analyze-string`
  with a native engine for the XSD 1.1/XPath dialect (flags `s m i x q`,
  back-references, reluctant and counted quantifiers, Unicode categories
  and blocks).
- Unicode 15.0 tables (generated by `tools/unicode-gen`) and
  `normalize-unicode`.
- Picture formatting: `format-integer`, `format-number` with decimal formats
  (`XPathBuilder::decimal_format`), `format-date`, `format-time`,
  `format-dateTime`.
- JSON: `parse-json`, `json-doc`, `json-to-xml`, `xml-to-json`.
- Serialization: `serialize` with the xml, xhtml, html, text, json and
  adaptive methods (`nimloth_xml::serialize_sequence`).
- Resources: `Resources` (opt-in documents, text, collections, file access,
  environment variables) for `doc`, `doc-available`, `collection`,
  `uri-collection`, `unparsed-text*`, `environment-variable`,
  `available-environment-variables`; `parse-xml`, `parse-xml-fragment`.
- Collations: UCA collation URIs (fallback collation), `collation-key`,
  default collation and host-declared collation URIs
  (`XPathBuilder::default_collation`, `XPathBuilder::collation`).
- `encode-for-uri`, `iri-to-uri`, `escape-html-uri`, `contains-token`,
  `random-number-generator`, `generate-id`, `id`, `idref`,
  `element-with-id`, `nilled`, `path`, `default-language`.
- The CLI resolves relative URIs against the working directory and may
  read files and environment variables.

### Changed (milestone 6)
- XML attribute nodes carry ID/IDREF(S) types from the DTD; `xml:id`
  values are normalized.
- QT3 runner: default static base URI is the test set file.

### Added (milestone 5)
- Function items: named function references, inline functions with
  closures (capture by value), dynamic function calls, partial application
  with `?`, function coercion, dynamic arrow targets.
- Maps and arrays: constructors (`map{}`, `[]`, `array{}`), lookups (`?key`,
  `?*`, `?(expr)`, unary `?`), `op:same-key` semantics, function, map and
  array sequence types with subtyping.
- Functions: `for-each`, `filter`, `fold-left`, `fold-right`,
  `for-each-pair`, `sort`, `apply`, `function-lookup`, `function-name`,
  `function-arity`, and all `map:` and `array:` functions.
- Adaptive serialization (`serialize_adaptive`), used by the CLI for maps,
  arrays and functions.

### Changed (milestone 5)
- `Item::string_value` and atomization are fallible (FOTY0013/FOTY0014 for
  function items); arrays atomize to their members.
- Casting doubles/floats to decimals yields the exact binary value.

### Fixed (milestone 5)
- Deeply nested arrays, maps and closures are created, compared, printed
  and dropped without recursion; nested function-item calls are bounded by
  the evaluation limits.
- References to clock/timezone-dependent functions are created at run time
  and never constant-folded.

### Added (milestone 3 completion)
- Static type inference for every subexpression; `--explain` shows the types.
- Compile-time reporting of necessarily failing type errors (XPTY0004,
  XPTY0019, XPTY0020), checked by running the real operation on sample values.
- The `//T[P]` → `descendant::T[P]` rewrite now applies to every predicate
  whose static type can never be numeric (e.g. `//book[@price]`).

### Added (milestone 4)
- Arbitrary-precision `xs:integer` and `xs:decimal` (exact `+ - *`).
- All date/time types (dateTime, dateTimeStamp, date, time, gYearMonth, gYear,
  gMonthDay, gDay, gMonth), durations (duration, yearMonthDuration,
  dayTimeDuration), hexBinary and base64Binary: lexical forms, canonical
  forms, complete casting table, comparison and arithmetic.
- Casts to `xs:NMTOKENS`, `xs:IDREFS`, `xs:ENTITIES`.
- Date/time functions: component extraction, `adjust-*-to-timezone`,
  `dateTime`, `parse-ietf-date`, `current-dateTime`/`-date`/`-time`,
  `implicit-timezone`; `sum`/`avg`/`max`/`min` over durations and dates.
- Implicit timezone and fixed current date/time in the dynamic context
  (`Evaluation::implicit_timezone`, `Evaluation::current_date_time`).

### Fixed
- General comparisons cast untyped operands to the other operand's dynamic
  type (not its primitive type).
- `distinct-values` treats equal date/time instants in different timezones
  as equal.
- Casts of integers beyond 128 bits to bounded integer types are range-checked
  correctly; ranges with huge bounds raise XPDY0130 instead of being empty;
  integer position arguments saturate.
- Invalid date/time lexical forms with huge years report FORG0001, not FODT0001.
- QT3 runner: `any-of` with an unevaluable alternative counts as unsupported.
- Stack overflows on deeply nested expressions and long operator chains:
  the parser uses precedence climbing, recursive phases check a measured
  stack budget, and tree walks (serialization, `deep-equal`, `base-uri`) are iterative.
- Implementation limits during evaluation now raise `err:XPDY0130`.
- `xs:numeric`, `xs:error` and `xs:NOTATION` in casts, constructors and sequence types.
- `fn:sum`, `fn:max`, `fn:min` keep (derived) result types correctly.
- Over-long decimal literals are rounded instead of rejected.
- Relative collation URIs are resolved against the static base URI.
- `cast as xs:anyType`/`xs:untyped` raise XPST0051 (was XPST0080);
  `document(...)` in a sequence type raises XPST0003; EQNames in the `xmlns`
  namespace raise XQST0070.
- Entities from an unread external DTD are reported as unsupported, not malformed.
- The CLI accepts expressions starting with `-`.

### Added
- Cargo workspace with zero third-party dependencies and `forbid(unsafe_code)`.
- `nimloth-xdm`: XDM items and sequences, arena node store with all axes,
  atomic types (string family, boolean, integer family, decimal, float, double,
  anyURI, QName, untypedAtomic), casting, comparison, arithmetic, sequence types,
  structured errors with W3C codes and locations.
- `nimloth-xml`: XML 1.0 + Namespaces parser (UTF-8/16, Latin-1, ASCII; internal
  DTD entities and attribute defaults; security limits) and a basic serializer.
- `nimloth-functions`: function registry, conversion rules and 87 built-in
  `fn:`/`math:` functions (117 arity signatures); HTML ASCII case-insensitive collation.
- `nimloth-xpath`: XPath 3.1 lexer, parser, compiler with constant folding,
  evaluator; `--explain` rendering.
- `nimloth` facade: `Document`, `XPath`, `XPath::builder()`, `Expression::context()`.
- `nimloth` CLI: `nimloth xpath` with files, stdin, namespaces, variables, `--explain`.
- QT3 conformance runner and benchmark harness.
- `xml:base` support in `fn:base-uri`; RFC 3986 reference resolution;
  `fn:resolve-uri`; absolute `file:` document URIs.
- HTML ASCII case-insensitive collation; `math:` functions.
- Lazy handling of range expressions in `count`, `empty`, `exists`,
  `subsequence`, `for` and general comparisons.
- `XPathBuilder::stack_budget`, `EvaluationLimits::max_stack_bytes`, `nimloth::Axis`.
- Mutation fuzzer (`tools/fuzz`).

### Changed
- `E//T[P]` is evaluated as `E/descendant::T[P]` when no predicate depends on
  position (up to 7× faster); hashed `distinct-values`; linear
  `innermost`/`outermost`; leading constant positional predicates on axis
  steps no longer materialize the axis.
