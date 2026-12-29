# Changelog

All notable user-visible changes. Format: Keep a Changelog; versions follow SemVer.

## [Unreleased]

Ten rounds of a search for bugs in all parts, and what they corrected. Most of the mistakes needed unusual input. These could
give wrong results with ordinary input:

- XSLT: templates for `descendant::x` had a higher priority than those for `x`, and a pattern whose predicate failed stopped the transformation.
- XQuery: `group by $x` changed `$x` for the clauses that run before the groups are made.
- XML Schema: values of unions with white space around them, and restrictions that change the types of alternatives.
- Dates in formats such as `[D01,1-2]` lost their leading zero.
- XPath: conditions such as `$x/(b, b) = $y` in a loop over `$x` could leave out matches when an index was used for them.

### Added

- `Resources::allow_files_below` lets programs read the files of one directory and below, and no others.
- `Stylesheet::from_file` compiles a stylesheet with the modules beside it, as those for schemas and rules do. Its errors have the file and the line.
- `ValidationReport::warnings`, `Report::warnings` of Schematron and `warnings` in JavaScript: what did not end the validation, such as a context of
  a rule that fails for a node. The program prints them.
- `Schema::warnings` also names the schema documents of `xsi:schemaLocation` that cannot be found, and `nimloth validate --use-locations` prints them.
- A warning for parameters that a stylesheet does not have.
- `Resources::skipped_entities`: the entities that documents of a program lack. The program warns about them everywhere.
- XSLT: whoever starts a transformation can give values for parameters of used packages as well.
- `Query::warnings`, and `warnings` of queries in JavaScript: types that an imported schema leaves out. The program prints them, and
  `Stylesheet::warnings` has them as well.
- In the inner crates: `SchemaBuilder::fallback` for a schema document that counts if there is no other for its namespace,
  `CompiledExpression::set_origin` for the place of an expression, `stack::with_budget`, `nimloth_xml::parse_file`, and `Item::identity`, which tells
  whether two items are the same map or array.
- Language server: definitions of parameters at `xsl:with-param`, also of those of `xsl:next-iteration`. Names mean what is in scope at the place:
  not what is in strings and comments, and not a variable of the same name elsewhere.
- Language server: names of packages that a stylesheet uses and their parameters, shadow attributes such as `_select`, `defaultAttributes` of schemas,
  `accumulator-after('…')`, and names in every script. Values for more attributes, such as `method` of `xsl:output`.
- JavaScript: `using` frees documents, programs and results where the language has it.

### Changed

- XSLT: a document that is not well-formed is `FODC0002` for `document()`, `xsl:source-document` and `xsl:merge` as it was for `doc()`, and not
  `NMLT0003`, which is its cause. Such a document with parameters for the output is `SEPM0017`, and such a schema is `XTSE0220` with the reason.
- XSLT: elements that a wildcard with `processContents="skip"` allows have the type `xs:anyType` when an instruction validates them, not
  `xs:untyped`.
- Errors that have a place show line and column also if they are in another document than the main one.
- The program `nimloth`: mistakes in options are the exit code 2 everywhere. A schema that is not valid is an error for `xquery` and `xslt` as well.
  `--schematron` refuses options that only mean something for XML Schema.
- `nimloth lsp` ends with an error if its input is not a message, instead of as if all were well.
- JavaScript: options of a wrong type are the error `NMLT0005` everywhere instead of having no effect. `entities`, `xinclude` and
  `skipUnknownEntities` also count for `transform` and `Schematron.validate`. `-0` for a declared integer type is `0`.
- XSLT: `Transformation::source` and `selection` count also after `source_uri`, and of several values for a parameter of a template the last one.
- XSLT: `xsl:import-schema` for a schema that is not found is a warning. What refers to its components is still an error.
- XML Schema: a type with a facet that this version does not know, such as one of an implementation, is left out with a warning, and is an error for
  what refers to it. The whole schema was refused.
- XQuery: decimal formats of the host in which a character has several meanings are the error `XQST0098`.
- The limit for the length of a result counts what is written, not what could still be written.
- Integers can have up to 315,653 digits.
- Schemas may take ten times as much work for one check before they are "too complex", and the error names the type. Sequences with many optional
  elements, restrictions of them, and sequences that restrict `xs:all` take much less work: with 800, 300 and 40 elements they were refused.
- An element without a namespace in a restriction is an error of the schema, not a facet that is not known.
- Schema documents that are read again and again with other overrides or namespaces, and modules of stylesheets that are included or imported again
  and again, are `NMLT0001` after two million and one million nodes. A few small files that refer to each other twice could fill the memory. The
  same is true for packages that are used again and again (one million nodes) and for the values of parameters of abstract patterns in Schematron,
  which can add ten million bytes to a schema.
- Messages: errors in the content of `json-doc` and `unparsed-text` name the file, `XTTE0590` names the parameter, `XTTE0780` the function,
  `XQST0059` the locations, and a module of a stylesheet that is not well-formed has the mistake in it as its cause. Errors in the default value of a
  parameter and in the result of a function are at the declaration, not at the call.
- Messages: static errors for names, prefixes, decimal formats and character maps in stylesheets have the file and the line.
- Messages: a file that is not well-formed is named, also by `Document::from_file` and if a schema or another document includes it. For an entity that is not loaded, the place is told, and the
  program says that `--entities` or `--skip-entities` helps. `XTDE3362` names the accumulator and `use-accumulators`, `XTDE0555` the element,
  `XTSE3020` says that a function needs its arity, `XTSE0150` that a stylesheet has another namespace than that of XSLT, and
  `derivation-ok-restriction.4` that `block` is the reason.
- `nimloth validate --schematron` shows the diagnostics of a finding behind it.
- `nimloth validate` writes control characters of a document as `\n` or `\u{85}`, so that each violation is one line.
- Expressions take another number of steps than in 0.4.0 if they are of one of these kinds. Of 31,780 expressions of the test suite, 188 do:

  | Expression | 0.4.0 | now | Reason |
  |---|---:|---:|---|
  | `contains(?, 'e')` in `let $f := contains(?, 'e') return //name[$f(.)]` | 89 | 91 | the arguments of a partial application are converted when it is made |
  | `fold-left(1 to 5, '', concat(?, '.', ?))` | 87 | 89 | the same |
  | `map:merge((map:entry('a', 3), map:entry('a', 4)), map { 'duplicates': 'use-last' })` | 37 | 39 | the option is converted as the specification says |
  | `sort(('2000-01-01', '1999-01-01'), (), xs:date#1)` | 1 | 26 | what can depend on the time zone is not calculated when compiling |
  | the same, compiling it | 61 | 38 | the same |
  | `exists(xs:date#1)` | 1 | 2 | the same |
  | `string-join#1 is string-join#1` | 3 | 0 | this type error is found when compiling |
  | `(1 to 20)[last() - 1]` | 103 | 7 | a position that is the same for all items is calculated once |
  | `string-to-codepoints("abcdefg")[last() - 1]` | 37 | 6 | the same |
  | `empty((1, 2, 3, current-time())[last() + 1])` | 28 | 16 | the same |
  | `(0, 1, current-time(), 4)[position() = 2]` in a comparison | 24 | 10 | the same |
  | `(1 to 5000)[position() = 2001 to 2020]` | 35,003 | 25 | the same |
  | `(3, 4)[$f()]` in `let $f := false#0 return (3, 4)[$f()]` | 14 | 8 | the same |
  | `map:put(map {}, 'foo', 1 to 5)` | 23 | 19 | a value takes one step when it is put into a map or an array, whatever its size |
  | `array:append(['a', 'b'], ('c', 'd'))` | 8 | 7 | the same |
  | `xs:integer(string-join((1 to 5000) ! '9'))` | 25,318 | 25,393 | calculations with long numbers and durations cost what they take |
  | `matches('ab', '^(a?b?){2,3}$')`, compiling it | 55 | 57 | loops in regular expressions whose content can be empty |
  | `matches('aaaaaaaaaaaaaaaaaaaa', '^(a*)*b$')`, compiling it | 84 | 94 | the same |
  | XQuery: `<r>{for $i in 1 to 100 return <a n="{$i}">{$i}</a>}</r>` | 905 | 606 | elements in content are made where they belong, and not copied there |

  Programs also take other numbers of steps for calls such as `count(//a)`, `sum(../a)` or `max($s)` that give the same in every turn of a loop, and
  for `(//a)[$i]` in one (the nodes are kept from the second time on), for `current-group()` with many items, for the lookup of a node among many
  that are beside it, for global variables and keys that fail (they are evaluated once), patterns with `key()` or a variable,
  `fn:base-uri` and `fn:lang` in deep documents, comparisons of long numbers in the mode for XPath 1.0, conditions such as `$x/(b, b) = $y` in
  loops, numbers with more than about 150 digits that become text in nodes, JSON, adaptive output and messages about equal keys, and elements with
  more than 64 namespaces. Schemas do for the checks of large content models, for more than seven attribute groups in one, and for wildcards that
  exclude more than 63 names.

### Fixed

- XPath: `group by`, static type errors for values whose type is only known to be more general than the required one, `-()`, empty arrays in
  comparisons and calls, `map(xs:numeric, …)`. `max`, `min`, `xsl:sort` and `order by` compare numbers of several types as values of one type,
  `xs:float` divides as `xs:float` with `idiv`, and the sum of one value keeps its type.
- XQuery: the variables of `group by` keep the type of their values: `group by $y := $b/@year where $y > 1995` works, as `$y` is untyped and not a
  string.
- XPath: `(1 to 3)/a` and `map{}/a` are `XPTY0019`, not `XPTY0020`. Names of calendars that are empty or have an unknown prefix are `FOFD1340`.
- XPath: comparisons of untyped values with dates, and sort keys that are dates, use the time zone of the evaluation, not UTC.
- Partial applications check their arguments at once: `substring((1, 2), ?)` is an error also if nobody calls it.
- XQuery: an element that is copied into a new one keeps that it has no default namespace (`xmlns=""` in the output, if the new one has one), and
  has the prefixes of the new one also below an element with the same prefix. It could also depend on how the content was written.
- XQuery: with `declare copy-namespaces no-preserve`, an element written directly in another one lost namespaces that it declares. It is no copy.
- XSLT: `xsl:include` and `xsl:import` say so if something in the module is not supported, such as an entity of a DTD that is not loaded. They said that it is not well-formed. Mistakes in documents that are read with `--stream` name the file.
- `xmlns=""` on an element that has no default namespace anyway made a difference for copies of it: they did not inherit the one of their new parent.
- Untyped values that are compared with an `xs:anyURI` lose the white space around them: `<a> urn:x </a> = xs:anyURI('urn:x')` is true.
- XQuery: errors of global variables cannot be caught by a `try` that only uses them. A declared encoding of a module counts. `switch` and
  `typeswitch` at the end of a function take no stack for calls. Errors in declarations name the module and the line where they are.
- Dates and times: `[D01,1-2]` and similar widths, time zones with unusual pictures. Rounding of `xs:float` in one step.
- Regular expressions: groups in loops whose content can be empty, and such loops with a least number of repetitions after an empty round.
- JSON: integers with many digits, limits for the length of `fn:xml-to-json`, equal keys after escaping. `fn:xml-to-json` refuses text in `null`, and
  ignores a wrong `escaped-key` of the outermost element.
- XPath: the types of the function items `parse-xml#1` and `analyze-string#2`, places of errors in `fn:parse-xml-fragment`, and `fn:deep-equal` for
  namespace nodes with a collation.
- Validation in XQuery and XSLT gives `xml:id` the type `xs:ID` without a declaration, and refuses values that are none. An element with children as
  `xs:untypedAtomic` is the error `XPTY0004` in XQuery.
- Serialization: thirteen mistakes with indentation, HTML, CDATA sections and declarations of namespaces. Elements whose type allows text beside
  elements are not indented after validation.
- XSLT: priorities of patterns with `descendant::` and `descendant-or-self::`, positions in patterns that start at a variable, composite keys
  with `NaN`, `xsl:analyze-string` for nothing, sort and merge keys that mix number types, `inherit-namespaces="no"` for grandchildren,
  `has-children()` in a streamed document after its content was read, reading a file that the transformation has written or is
  writing (`XTDE1500`), validation of constructed attributes whose type is a union or has names.
- XSLT: base URIs of copies with a relative `xml:base` and of processing instructions, entities and document nodes in trees that built-in rules copy,
  namespaces of what is copied with `inherit-namespaces="no"` or `copy-namespaces="no"`, accumulators for documents of the host.
  Values for attributes of `xsl:result-document` that are not permitted are `XTDE0030`. Attributes such as `xsl:new` on elements of XSLT are ignored in
  stylesheets for later versions. A file that was looked for but is not there can be written.
- XSLT, streaming: `head(*) | head(b)` and the like, rules of accumulators for the end of an element that use other accumulators, and paths such as
  `copy-of(section)//section/p` if sections are in each other. These were refused with `NMLT0002`.
- XSLT, packages: the rules for compatible signatures, for names in `xsl:expose`, for private components in `xsl:accept` and for modes in
  `xsl:override`. `function-name(xsl:original#1)` is the name of the function. Several global context items (`XTSE3087`), default modes that are not
  declared (`XTSE3085`), and modes in reserved namespaces (`XTSE0080`) are errors.
- XSLT, versions: text value templates in `version="1.0"` do not follow XPath 1.0, and unknown standard functions are errors there. In later versions
  `xsl:fallback` counts for elements that are permitted elsewhere.
- XSLT: all `xsl:import-schema` for a namespace count, not only the last one. Dynamic calls of `fn:key` are `XTDE1260`, names such as `Q{urn:x}a` for
  `xsl:element` and `xsl:attribute` are `XTDE0820` and `XTDE0850`. A static variable that is declared again needs a value of the same type.
  `indent="yes"` and `indent="true"` do not conflict. A single attribute `xml:id` can be validated without a declaration.
- XSLT: `xsl:namespace-alias` copied the namespace that it replaces with the other prefix. Where an element declares that prefix itself, the result
  differed from run to run.
- XSLT: spaces in `href` of `xsl:result-document` and `xsl:source-document` become `%20`. With `version="1.0"`, unknown functions after `=>` are
  errors when they are called, as others are. Several `xsl:import-schema` for a namespace that every processor knows do not define it twice, nor
  does a schema that brings its own document for it. The same is true for `import schema` in XQuery.
- Errors in global variables, parameters, keys, accumulators and function items name the module and the line of their declaration, not of what uses
  them, also in Schematron. Errors in calls with `=>` are at the name of the function. Those in `use-when`, static variables and shadow attributes
  had the place in the expression, without the stylesheet, and so had `err:line-number` of XQuery for errors in functions of stylesheets.
- XSLT and Schematron: an error in a pattern means that the node does not match (§5.5.4), with a warning.
- XML Schema: unions keep the member that the text as written belongs to, `block` and `final` count for members of unions, bounds that the base type
  does not have, durations of more than 2^40 months, wildcards of extensions, type alternatives and their defaults in restrictions, fields of
  identity constraints that select too much beside empty ones. A root type that does not exist is one violation, not two. Names in `notQName` of an
  included schema without a target namespace belong to that of the including one. Bounds need not match the patterns of the base type, and those that
  cannot be compared, such as `P1M` and `P30D`, are no error. A fixed `maxInclusive` does not forbid a narrower `maxExclusive`, and so on.
- XML: entities in documents with `standalone="yes"`, line numbers with lone carriage returns, default values after a parameter entity that is not read.
- The program: working directories that are the root of a drive, `file:///C%3A/…`, `--xinclude` and `--skip-entities` together with `--schematron`,
  environment variables that are not Unicode (they ended the program), and file names with `\` on other systems than Windows. `xsl:result-document`
  with an `--output` on a network path, `FILE:///` in capital letters, and `--svrl` in a directory that does not exist yet. `nimloth xslt` refuses
  prefixes for `--namespace` that are no names, as the other commands do. With `--svrl -` violations of a schema are on standard error; they were
  only in the exit code.
- Language server: variables after a comment, declarations with elements that have an apostrophe, `;` or `(:` in their text, CDATA sections with
  `expand-text`, and `xsl:use-attribute-sets` of elements of the result. There are no proposals in strings, comments and text, and declarations in
  strings of queries are none. Attributes with braces follow the same rules. DTDs and entities are not checked as documents, and count for others
  also before they are saved. No errors stay after the schema, module or package that they came from has become something else, and a schema that is
  open and not complete counts, not its file. Modules in other folders than the main one are found, variables after `default return` are known,
  those of `xsl:try` end at `xsl:catch`, and `href` with braces leads nowhere. Elements that have no end yet count in the outline. The extension for
  VS Code ends each server that it has started, and can start another one if a program does not answer.
- Schemas in which a type with an assertion is needed by many others in a row could overflow a stack of 1 MiB. That is `NMLT0001` now.
- JavaScript: `Atomic` of the type `QName` with a prefix that is no name or has no namespace, decimals without digits of the binary number, causes of
  errors that belong to an earlier one, values that have no text, types of results with any prefix for `xs`, and memory that `Nimloth.validate` and
  `validateStream` for a node kept in long loops.

These took time with the square of the input, or steps that nobody counted: functions that pass a long sequence with a declared type to
themselves, restricted unions in unions, restrictions of large `xs:all` groups with wildcards, `xsl:evaluate` in stylesheets with many functions,
`map:merge` in `fold-left`, elements with many namespaces around them, global variables and keys that fail, base URIs of deep documents, elements with
a choice of many others (with 400, validation takes a ninth of the time). Keys, accumulators and numbers of temporary trees no longer stay in memory:
100,000 trees took 329 MB, and take 17 MB now. More of the same:

- `$s[$i - 1]`, `$s[$i + 1]`, `$s[last() - $i]`, `$s[position() = $i - 1]` and `$s[current()]` looked at every item. For every `$i` of 20,000 this
  took 25 s, and takes 0.1 s now. The same is true for `$s[position() = ($i, $i + 1)]`, `$s[position() = $i to $j]`, `$s[position() > $i][1]`,
  `exists($s[position() > $i])` and `$s[position() != last()]`.
- What is the same in every turn of a loop, or for all elements that have the same parent: `count(//a)`, `sum(../a)`, `max($s)`, `(//a)[$i]`,
  `$s[@b][$i + 1]`. It is kept from the second time on.
- `//item[../@id = $x]`, `//order[@cust = $x][1]` and `//order[@cust = $x][last()]` in loops looked at all items each time. With 4,000 orders this took
  more than 38 s, and takes 0.2 s now. The same is true for data from JSON: `$rows[?id = $x]`, `$data?orders?*[?customer = $x]`, and
  `sum($data?orders?*?price)`.
- Conditions with `$s/@id`, where `$s` are many nodes, compared all pairs: `//invoice[@supplier = $s/@id]` took 5.5 s for 8,000 invoices, and takes
  0.05 s now. The same is true for paths with variables in their predicates, such as `//supplier[@country = $g]/@id`, for `parent::order/@id`, for
  `let $s := //supplier/@id` in documents with a schema, and for `=` and `fn:index-of` with long lists of `xs:double`, as from JSON, or `xs:decimal`.
- Conditions inside of conditions: `//invoice[line[@product = $p]]` and `exists($x/line[@product = $p])` use an index as `line/@product = $p` does.
- Numbers of several levels, such as `count(preceding-sibling::h1)` followed by `count(preceding-sibling::h2)`, and
  `count(preceding-sibling::invoice[@paid = 'yes'])`.
- Many lookups in turn: with nine different ones such as `//product[@code = $x]`, or a table with 17 columns, none had an index any more.
- Loading of stylesheets with thousands of functions, templates or variables.
- Shares of a whole, such as `@qty div sum(../../order/item/@qty)` and `count(ancestor::orders//item)`: the sum is kept for all items below the same
  element.
- XQuery: `<r>{for $x in … return <a>…</a>}</r>` made each element for itself and then copied it. 300,000 elements took 1.7 s and 600 MB, and take
  0.6 s and 77 MB now. This holds for `if`, `switch`, `typeswitch`, `let` and `!` in content as well.
- `nimloth xpath` wrote each line on its own: 200,000 numbers took 0.9 s, and take 0.04 s now.
- `$a = $b` for two long sequences, also the first time.
- Long values in maps and arrays: `map:put`, `map:entry`, `array:append` and `array:put` went through the value that they store, and `$map?key` copied
  the one that it found. `current-group()` counted all items each time.
- Parameters and functions of the type `element(a)*`, which looked at all nodes again for each call.
- Copies of elements with many namespaces around them, and literal result elements in stylesheets with many. Elements in each other that have
  them from the same place share them now.
- More than a few hundred violations of a schema or a DTD: 20,000 took 13 s, and take 0.6 s.
- Schematron: every expression had a list of all prefixes of its own.
- Chains of attribute groups with `notQName` or `notNamespace`, and patterns of XSLT with thousands of alternatives.

## [0.4.0] - 2026-12-22

Validation in practice: XML Schema and Schematron in one call with one report, violations while a document is read, profiles that show what takes
time, and a language server that shows errors in the editor. Rules for electronic invoices take 20 to 74% less time.

Threads that share a document no longer slow each other down, and a search for bugs in all parts corrected many results; they are listed below.

### Breaking changes

- `Violation` has a new field `line`, and its text ends with `(at /a/b, line 7)` where the line is known.
- Errors in schemas have their document and line in `Error::origin`, and no longer the URI in the message.
- In the inner crate `nimloth-xdm`, `Origin` has the new field `expression`: the text of the expression and the place in it.

### Added

- `nimloth lsp`, a language server: editors show errors in stylesheets, rules, schemas, queries and documents while one writes them,
  propose names, go to definitions and show signatures and an outline. See [docs/editors.md](docs/editors.md). An extension for VS Code is
  in `editors/vscode`.
- `StylesheetBuilder::check` and `SchemaBuilder::check` of Schematron give all errors at once, with the place in the expression.
- `Validator` checks a document against an XML Schema and rules of Schematron in one call. Its `ValidationReport` has one list of
  problems with code, message, place and line. JavaScript has the same as `Nimloth.validate`.
- `Schema::assess_reader` finds the violations in a document while it reads it, without having it in memory. In JavaScript:
  `Schema.validateStream` and `validateStreamAsync`, for pieces, files and web streams.
- Schematron: phases with a condition (`when`). With the phase `#ANY`, each document chooses its phase.
- Profiles: `Transformation::profile` and `schematron::Validation::profile` tell how often templates, patterns, functions, variables
  and expressions ran, and how many steps and how much time they took. On the command line and in JavaScript it is the option `profile`.
- Violations of XML Schema have the line also in JavaScript, and on the command line always.
- JavaScript: the report of `Schematron.validate` has the `phase`, the one that a document has chosen.
- `Resources::add_string`: a file whose text is already decoded, so that no encoding matters. `Resources::remove` forgets a document, text or reader.

### Changed

- Threads that use the same document no longer wait for each other. With 16 threads, expressions on a shared document run 2 to 13 times
  as often in a second as before, and validation against XML Schema twice as often.
- Predicates and conditions that ask for nodes stop at the first one: `b[following-sibling::b]`, `[../b]`, `xsl:if test="preceding::b"`, and
  patterns with them. With many nodes the time no longer grows with the square of the input, and expressions with such predicates take fewer steps.
- Documents keep a list of their nodes by name once many are looked for. Rules for electronic invoices (EN 16931) take 36 to 74% less
  time on large invoices and 20 to 37% less on small ones.
- Arithmetic and comparisons of single values no longer copy them: calculations over many numbers take up to 45% less time,
  predicates such as `[@price > 50]` up to 33%.
- The number of steps of these XPath expressions is smaller than in 0.3.0, so limits that were enough for them still are. The others that we
  compared take the same: 29,957 expressions of the test suites, and 370 more, most with values of five sizes. Long rows such as
  `$u + $u + …` with n operators still take 2n + 1 steps. For the document of `tests/integration/tests/step_counts.rs` with three `item`,
  and for one with 100 elements `e` that have a child `f`:

  | Expression | 0.3.0 | 0.4.0 | Reason |
  |---|---:|---:|---|
  | `//item[@id]` | 29 | 20 | a predicate that asks for nodes stops at the first one |
  | `//item[following-sibling::item]` | 26 | 20 | the same; with 100 elements `e` it is 5,254 and 202 |
  | `//item[../wanted]` | 44 | 35 | the same, now also for paths that go up or aside first |
  | `exists(../order)` | 3 | 1 | the same for conditions, `exists`, `empty`, `some` and `every` |
  | `//e` with 100 `e` | 204 | 103 | elements and attributes are found by their name in documents that are not small |
  | `//zz` in the same document | 204 | 3 | the same |
  | `distinct-values((1 to 100) ! (1 + . div 1000000000000000000))` | 5,954 | 1,004 | numbers that are almost equal are no longer compared with each other |
  | `distinct-values((1.2, 1.2000000000000001))`, compiling it | 32 | 31 | the same |

### Fixed

- `nimloth validate` with a schema and rules prints the violations of the schema even if a rule raises an error because of them.
- Errors in documents that a schema of Schematron includes have the right line.
- JavaScript: an error in an expression of a stylesheet has the line in the stylesheet, not that in the expression.
- XQuery: the declared type of a result counts also if a function without one ends with the call (`local:f` calls `local:g` as
  its last step). Before, the value came out unconverted and unchecked.
- References such as `compare#2` and calls with `?` keep the default collation, base URI and namespaces of the place where they are written,
  also when another module calls them. Functions passed as an argument have the signature that the parameter asks for.
- Dates and times: fractions of a second just before a full minute, times plus whole days, many digits in `fn:parse-ietf-date`. A
  current time without a time zone gets the implicit one.
- Numbers: decimals become `xs:float` in one step, `fn:round` and `fn:subsequence` just below a half, comparisons of ranges with one
  number, grouping of numbers that are almost equal. Decimals have at most the documented number of fractional digits; results
  that are smaller become 0.
- Regular expressions: empty groups before others in `fn:analyze-string`. JSON: escaped keys in `fn:xml-to-json`, white space that only
  Unicode knows.
- Serialization: white space with `indent`, carriage returns in CDATA sections, separators between items, namespace nodes.
- XSLT: `xsl:break` and `xsl:next-iteration` beside `xsl:on-empty`, errors of global variables in `xsl:try`, patterns with
  `descendant-or-self::` for attributes, `xsl:merge` and `xsl:evaluate` in packages, `new-each-time` together with `cache`,
  positions in filtered patterns, arrays with the built-in rules. Patterns with `intersect`, `except`, positions or paths from the root in
  parentheses match what the same expression selects, also below elements without a document node, and if a path in the middle of them starts at the root: `y/(//c) except z`.
  Package versions such as `2.0-beta.*` are valid in ranges.
- XSLT: two attributes with the same prefix and different namespaces could come out as one namespace or as XML that is not well-formed.
- XSLT: `current-grouping-key()` and `current-merge-key()` of untyped values are strings. Static expressions have neither the default collation
  nor the backwards compatibility of the stylesheet. Sort keys are in the unnamed mode, and attribute sets do not see a merge group.
  `xsl:accept` leaves parameters alone, and overriding parameters need not be required.
- Results in parts with `doctype-system` or `standalone` raise `SEPM0004` for text beside the element, instead of writing it.
- Positions beyond 2^53 and, in WebAssembly, beyond 2^32: `(1 to 5000000000)[5000000000]`.
- XML Schema: identity constraints with `xsi:nil`, fixed and default values of empty elements, an empty `xsi:schemaLocation`. Restrictions of
  `xs:all` groups with more than about 12 elements are no longer "too complex". Schemas with `vc:` attributes keep lines and base URIs.
  Documents from a resolver that have no URI can include each other in a circle, come twice, and have `xml:base`.
- Schematron: variables that hide others. Which one a name means is decided where it is written.
- XML: `fn:parse-xml-fragment` checks the text declaration. Collections of a directory have valid URIs, and
  `fn:uri-collection` knows directories. Collections that are replaced do not bring back documents that were removed.
- XML Schema: elements with `xsi:nil` whose type is abstract are not valid. `xs:override` replaces what is in an `xs:redefine`, and does not reach
  the document that is redefined. Schematron: a variable that is declared twice with two prefixes for one namespace is an error.
- Type tests of functions such as `concat#2000000000` and of partial applications in many levels ended the program.
- Memory: functions that programs pass to each other no longer keep them in memory for good. Rules of Schematron do not start
  a thread for each pattern.
- Input of a host that has no end is given up when the steps are used up or the work is cancelled. A panic of a host function that the host
  catches does not leave the thread with less stack.
- The program `nimloth`: files that cannot be read are the exit code 3 everywhere. On Windows, a copy of the input with the same
  times is not taken for the input.
- XSLT: `start-at="+5"` is an error.
- When a budget ends at a variable that an inline function uses from outside, the error names the body of the function. Its place was empty.
- JavaScript: the option `htmlVersion` of `transform`, dates beyond the year 9999, files given as strings that name another encoding, views of
  any type as one piece of a stream. Results are freed if a handler such as `onMessage` throws.

These took time with the square of the input, or steps that nobody counted: names of attributes, `fn:remove` and `array:remove` at the ends,
`map:merge` with `combine`, groups of near numbers, long pictures, `xsl:number` with many names, constructors with many namespaces, string
constructors with many parts, queries with many functions or variables (whose memory grew in the same way), many static variables, packages
that are used again and again, patterns with several `//`, and values with a type that grow by one item at a time. Steps that were not
counted before count now, so that very large input of these kinds can reach a limit earlier.

## [0.3.0] - 2026-12-20

Functions of the host program in stylesheets, queries, Schematron and JavaScript, and much more speed: stylesheets are 1.3 to 2.7 times as
fast, parsing takes 45% less time, and several kinds of expressions no longer take time with the square of the input.

### Breaking changes

None for the crate `nimloth`, the program and the JavaScript API. In the inner crates, whose interfaces are not promised:

- `nimloth-functions`: `FunctionContext::decimal_format` returns a reference.
- `nimloth-xml`: `PartWriter` collects its output. Instead of `write` and `finish` it has `part`, `end`, `take_text` and `take_bytes`.

### Added

- XSLT, XQuery and Schematron: functions of the host program. `function` of their builders takes a closure, `declare_function` a
  signature whose calls every run answers with a `SharedFunctionHost` (`Transformation::functions`, `Execution::functions`,
  `Validation::functions`). Errors come out unchanged, and programs can catch them.
- JavaScript: the option `functions` makes functions callable from XPath, XSLT, XQuery and Schematron. `streamAsync` waits for
  promises. What a function throws is the `cause` of the error.
- JavaScript: `compileSchematron` has the option `namespaces`, for the names of functions.
- XSLT: `Transformation::text_results` keeps results only as text. They are serialized while they are made, without a tree. The
  program `nimloth` uses it.
- `Error::limit_kind` tells which limit was exceeded: the steps of the budget, the depth or another one.
- `Expression::external_variables`: the external variables that an expression reads.
- `FunctionCall::index`: which of the declared functions is called, without comparing names.

### Changed

- Rows of `+`, `-`, `*`, `div`, `idiv` and `mod`, of `and`, `or`, `||` and `|` can have any length. More than 200 operators were
  the error `nmlt:NMLT0001`, in debug builds sometimes 60. The steps for such rows with more than 32 operators can be fewer.
- Parsing to a tree takes 45% less time, and the tree of a document a third less memory
  ([performance.md](docs/performance.md)).
- `fn:replace`, `fn:tokenize` and `fn:matches` are faster with expressions of plain characters, such as `', '` or `[0-9]`, and
  `fn:format-number` with the same picture again.
- Stylesheets are 1.3 to 2.7 times as fast, depending on what they do: copies, tables and rules most, groups least. The results are
  the same ([performance.md](docs/performance.md)).
- The time for these no longer grows with the square of the input: comparisons with `preceding-sibling::a/@b` and the other axes beside a
  node, `count(preceding::a)`, `a[$i]` in a loop, `fn:index-of` with the same sequence, `fn:path`, and sequences that get one more item again and
  again. With 4,000 rows that is 20 to 1,000 times as fast ([performance.md](docs/performance.md)). Except for growing sequences, the
  steps are fewer as well.
- Stylesheets with many template rules for the same elements that differ in a condition, such as `field[@type = 'date']`, find the
  right one without trying all of them.
- The programs of releases are optimized over the borders of crates.

### Fixed

- XSLT: the pattern `document-node()` in parentheses, such as `(document-node())`, matched nothing.
- The guide said that the crate has no features.

## [0.2.0] - 2026-12-19

Functions, time and errors of the host program for XPath, ISO Schematron, streaming in JavaScript, and more speed. The packages for Rust
and JavaScript have the same version again.

### Breaking changes

In the crate `nimloth`:

- An `Evaluation` (what `Expression::context` returns) cannot be moved to or shared with another thread any more, because it can borrow data of
  the caller. Send the `Expression` or a reference to it instead, and call `context` in the thread that evaluates.

None for the program and the JavaScript API. In the inner crates, whose interfaces are not promised:

- `nimloth-functions`: `FunctionContext::current_date_time` is now `clock().now()?`.
- `nimloth-xpath`: `ProgramContext::now` is now `clock`.

### Added

- The package for JavaScript is on npm: `npm install nimloth`. Its first version there is 0.1.1, with the code of
  Nimloth 0.1.0.
- JavaScript: `Stylesheet.stream` and `Stylesheet.streamAsync` transform documents while they are read and pass results on while
  they are made, so that both can be larger than the memory. `streamAsync` takes web streams and needs an engine with
  Promise Integration for WebAssembly (`canStreamAsync`).
- ISO Schematron: `nimloth::schematron` validates documents with phases, abstract patterns and rules, diagnostics, and functions
  and keys of XSLT, and writes reports in SVRL. On the command line it is `nimloth validate --schematron rules.sch`, in JavaScript
  `compileSchematron`. For all 1,203 tests and examples of the European rules for electronic invoices (EN 16931) it finds the same as
  the published stylesheets.
- XPath: functions that every evaluation answers itself, with borrowed data (`XPathBuilder::declare_function`, `Evaluation::functions`,
  `FunctionHost`). Errors of other libraries go through an evaluation unchanged (`Error::with_source`, `Error::source_as`).
- XPath: `XPathBuilder::block_function` takes functions away, `Expression::function_uses` lists the functions that an expression names with
  the literals among their arguments, and `Expression::static_type` gives the type of the result as a `SequenceType`.
- `without_clock` for expressions, queries and stylesheets: then what needs the current time is the error `XPDY0002`.
- The features `xsd`, `xslt`, `xquery` and `schematron` of the crate `nimloth`. All are on by default; without them there are XML and XPath.
- The number of steps that XPath expressions take is stable within a minor version, from 0.2 on (see the guide).

### Changed

- Parsing takes about 30 % less time, streamed transformations about 25 %. `fn:key` no longer takes time for each node that it
  finds, if it looks for one value in a whole document.
- JavaScript: the module is compiled for speed. It needs 40 to 50 % less time and is larger (7.8 MB, 3.0 MB with gzip).
- JavaScript: `system-property('xsl:supports-streaming')` is `yes` with the option `checkStreamability`.
- JavaScript: calls during a transformation of the same instance, from a function that it calls, are the error `NMLT0005`.

### Fixed

- The system clock is only read if an expression needs the time. On `wasm32-unknown-unknown`, which has none, every evaluation without a fixed time
  panicked; now only what needs the time is an error (`XPDY0002`).

## [0.1.0] - 2026-12-18

The first release. It has no dependencies and no `unsafe` code, and needs Rust 1.85.

- **XPath 3.1** with the whole function library, types of schemas, and functions written in Rust. Every applicable test of
  the W3C suite QT3 passes.
- **XQuery 3.1** with all optional features except static typing. Every applicable test of QT3 passes.
- **XSLT 3.0** with packages, schemas and streaming: documents and results can be larger than the memory. 99.3 % of the
  applicable tests of the W3C suite pass.
- **XML Schema 1.1**: validation of documents, also while they are streamed, and typed data for all three languages. 99.4 %
  of the applicable tests of the W3C suite pass.
- **XML** 1.0 and 1.1 with namespaces, DTD validation, XInclude, and serialization as XML, HTML, XHTML, JSON and text.
- **Limits** for depth, size and work, and cancellation, for input that is not trusted. Files and the network are closed
  unless the host opens them.
- The program `nimloth` for the command line, and a package for JavaScript (WebAssembly) for browsers, Node.js, Deno and Bun.

[CONFORMANCE.md](CONFORMANCE.md) lists the known limitations. How Nimloth got here is in the
[development log](docs/development-log.md).

[Unreleased]: https://github.com/BasementPilot/nimloth/compare/v0.4.0...HEAD
[0.4.0]: https://github.com/BasementPilot/nimloth/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/BasementPilot/nimloth/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/BasementPilot/nimloth/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/BasementPilot/nimloth/releases/tag/v0.1.0
