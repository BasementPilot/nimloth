# Performance

Correctness first; no optimization lands without tests, and no claims without
measurements.

## Harness

`cargo run --release -p nimloth-bench` (tools/bench) — `std::time::Instant`,
`std::hint::black_box`, deterministic generated workloads, median of samples.

## After milestone 8 (2026-12-15, Windows, release build)

The workload of the "Initial baseline" below. Newer numbers are in the sections after this one. Machine timings vary by ±15% between runs; compare old and
new builds side by side before drawing conclusions.

| Benchmark | Median |
|---|---|
| parse document | ~22 ms |
| compile `//book[@price > 50]/title` | 7.0 µs |
| `count(//book)` | 0.75 ms |
| `//book[@price > 50]/title` | 6.0 ms |
| `sum(//book/@price)` | 5.2 ms |
| `(//book)[last()]/@id` | 1.4 ms |
| `//book[author = 'Author 7'][1]` | 11.2 ms |
| `count(//title/ancestor::*)` | 3.6 ms |
| `distinct-values(//author)` | 3.5 ms |
| `sum(for $i in 1 to 100000 return $i * $i mod 7)` | 37.4 ms |

The `//` rewrite is responsible for most of the gain; `[1]` after a path
step (`//book[author = 'Author 7'][1]`) still uses the child-axis expansion
because the positional predicate makes the rewrite invalid.

## Threads with the same document (2026-12-22)

`cargo run --release -p nimloth-bench -- threads` does the same work in up to 16 threads, with one document for all of them and with one for
each. Before, all of them changed one counter for every node (ADR 0038). Runs a second with 16 threads and 5,000 orders (490 KB), two
measurements each, on a machine with 16 logical processors:

| Work | One document, before | One document, now | One for each, now |
|---|---|---|---|
| `count(/orders/order)` | 2,559 / 2,513 | 34,168 / 27,411 | 32,196 / 26,755 |
| `count(//item)` | 10,027 / 10,255 | 72,776 / 70,843 | 73,561 / 68,842 |
| `count(//order/@id)` | 1,684 / 1,795 | 15,108 / 13,718 | 14,600 / 13,474 |
| `sum(//item)` | 3,298 / 3,672 | 5,867 / 5,883 | 6,215 / 5,693 |
| `count(//order[@day = '7']/customer)` | 1,175 / 1,211 | 4,427 / 4,302 | 4,374 / 4,467 |
| XML Schema: assess | 126 / 126 | 280 / 245 | 280 / 255 |

XQuery with groups and a copy with XSLT varied by a factor of two between runs, before and after, so nothing can be said about them. One thread alone is
as fast as before within the variation of the measurement.

## Stylesheets (0.3.0, 2026-12-19)

`cargo run --release -p nimloth-bench -- xslt` runs eight stylesheets on 20,000 orders (2 MB) that are parsed before, with
serialization; `-- write <folder>` writes them and the document for other processors. Best times in ms of two rounds in alternation,
those of libxslt through lxml 6.2.1 on the same machine:

| Stylesheet | 0.2.0 | Now | libxslt |
|---|---|---|---|
| `identity`: template for `@*\|node()` | 115 | 53 | 50 |
| `table`: sorted table in HTML | 228 | 111 | 95 |
| `rules`: several rules, parameters, white space stripped | 179 | 92 | 90 |
| `keys`: groups with keys | 77 | 54 | 128 |
| `recursion`: named template that calls itself | 71 | 40 | 24 |
| `functions`: recursive `xsl:function` | 27 | 17 | |
| `strings`: regular expressions and functions of strings | 129 | 82 | |
| `groups`: `xsl:for-each-group` | 28 | 22 | |

Profiles showed no single slow place but many small allocations:

- Strings of nodes and values are borrowed where they are only read (`string_value_cow`), and the atomized value of one item
  needs no list (`Atoms`).
- Elements whose names and attributes fit the namespaces around them are written without looking for prefixes, and the serializer
  keeps the names of open elements in one buffer.
- `@* | node()` is not sorted, because its operands are in order one after the other. `xsl:sort` moves indices.
- Siblings with the same rule share their context, and the searches of one regular expression in one string their memory.

The benchmark asks for text (`Transformation::text_results`), as the program `nimloth` does. Then the serializer gets start tags, texts
and ends directly, and only the first nodes of a result become a tree (ADR 0031). On top of the rest, that makes `identity`, `table` and
`rules` 7 to 14% faster and changes nothing for the others, whose results are small or whose time goes elsewhere. The whole program,
with parsing, takes 109 instead of 123 ms for `identity` and 167 instead of 182 ms for `table`, with 24 instead of 27 MB and 25
instead of 30 MB.

Xalan in Java 21 is still faster after warming up. With parsing, best times in ms: `identity` 23, `table` 52, `rules` 24, `keys` 25,
`recursion` 18. Its first run in a process takes 278 ms for `identity` and 339 ms for `table`, not counting the start of Java.

### Short ways for small expressions and patterns

Most expressions in stylesheets are as small as `@id`, `@*|node()` or `$gross > 100`. They have their values without an evaluator now
(`eval/short.rs` in `nimloth-xpath`), and patterns of names and kinds, such as `order/item`, are compared without one
(`simple` in `run/pattern.rs` of `nimloth-xslt`). The rules for the names of elements that came last are remembered, and rules without
content need no context. This came after the table above. Best times in ms of three rounds in alternation, on one core while other programs
were running, so only compare them with each other:

| Stylesheet | Before | After |
|---|---|---|
| `identity` | 58 | 43 |
| `rules` | 114 | 90 |
| `keys` | 64 | 58 |

The others are the same within the variation of the measurement (4%): they spend their time in functions, sorting and calls. Both ways take the
same steps from the budget, which `crates/nimloth-xslt/tests/short_expressions.rs` checks together with values and errors.

### Parser and tree

The same document of 2 MB, `parse_str` only, best times of three rounds in alternation:

| | Before | After |
|---|---|---|
| Parsing | 28.7 ms | 15.7 ms |
| Dropping the tree | 1.35 ms | 0.14 ms |
| Memory of the tree | 10.8 MB | 7.2 MB |
| Most memory while parsing | 16.7 MB | 17.8 MB |
| Requests for memory | 420,000 | 80,000 |

Requests for memory were about 39% of the time before. Now all values of a tree are in one string (`Texts`), raw names and values of attributes are
borrowed from the text of the document unless references or line ends change them (`RawAttribute`), and the names of open elements are in
one buffer. Long stretches of ASCII are skipped at once when characters are checked. Large trees give back the memory that they reserved but do not
need; for that moment, some of it exists twice.

### Numbers, patterns and arguments

After that, best times in ms of three rounds in alternation, on one core:

| Stylesheet | Before | After |
|---|---|---|
| `table` | 105 | 95 |
| `rules` | 77 | 74 |
| `recursion` | 43 | 38 |
| `functions` | 18.0 | 15.6 |
| `strings` | 81 | 47.5 |

`identity`, `keys` and `groups` are the same within the variation of the measurement.

- Regular expressions that are only characters one after the other, such as `, ` or `[0-9]`, are searched in the text directly
  (`each_plain` in `regex/mod.rs`). Whether an expression matches the empty string is found out once.
- Decimals and numbers in text with up to 15 digits become doubles with one exact division instead of through text.
- Arguments that have the expected type are not converted, and calls with up to three arguments need no memory for them.
- `fn:format-number` remembers the last picture.

All of them take the same steps as before. What is left is spread over many small places.

### Single values and nodes by name (0.4.0)

Best times in ms of three rounds in alternation, while other programs were running:

| Expression | 0.3.0 | 0.4.0 |
|---|---|---|
| `sum(for $i in 1 to 100000 return $i * $i mod 7)` | 45.9 | 25.4 |
| `count((1 to 1000000)[. mod 7 = 0])` | 316 | 197 |
| `//book[@price > 50]/title` | 4.15 | 2.78 |
| `empty(//book[title = 'none'])` | 3.31 | 1.69 |

Constants and variables with one value are used where they are, and comparisons of a node with a number or a string do not copy its text. Compiling
expressions to closures would not have gained anything (ADR 0036). The stylesheets above gain little: `functions` about 10%, the
others nothing that the measurement could tell from its variation.

The rules for electronic invoices of EN 16931 (`nimloth-bench rules`), one validation in ms. Lists of nodes by name (ADR 0029) and patterns tried
in an order that leaves more of them out made the difference:

| Invoice | 0.3.0 | 0.4.0 |
|---|---|---|
| UBL, example | 10.8 | 6.8 |
| CII, example | 6.6 | 5.3 |
| UBL, with many lines | 441 | 284 |
| CII, with many lines | 1,153 | 300 |

Loading the rules takes 75 (UBL) and 62 ms (CII) in the program, and about 120 and 90 ms in Node.js, where a validation of the examples
takes 12 and 9 ms. Saving compiled rules would therefore gain little for programs that keep them.

### Work that grew with the square of the input

All kinds of expressions were measured with 1,000, 4,000 and 16,000 rows. Where four times the rows took sixteen times as long, every row
looked at all others again. Now that takes about four times as long (ADR 0029). Times in ms:

| | 4,000 rows before | now | 16,000 rows before | now |
|---|---|---|---|---|
| `/r/o[not(@g = preceding-sibling::o/@g)]` | 1,837 | 3.2 | 29,976 | 13 |
| `count(preceding::c)` for every row | 740 | 1.7 | 13,362 | 6.6 |
| `count(following-sibling::o)` for every row | 137 | 1.5 | 2,402 | 6.1 |
| `/r/o[$i]` for every `$i` | 130 | 2.8 | 2,304 | 12 |
| `path()` of every node | 165 | 4.5 | 2,559 | 16 |
| `index-of(/r/o/@id, @ref)` for every row | 3,837 | 5.0 | 66,502 | 19 |
| `fold-left` that appends to a sequence | 71 | 3.6 | 2,605 | 14 |

Template rules for the same name that differ in a condition were tried one after the other. Times in ms for 4,000 elements:

| Rules | 1 | 400 before | 400 now |
|---|---|---|---|
| `o[@g = 17]` | 4.5 | 574 | 4.7 |
| `o[z17]` | 3.5 | 251 | 3.5 |
| `*[@z17]` | 4.5 | 1,099 | 3.6 |

Of 110 kinds of expressions, two still grow faster than the input, both with strings: `substring($s, $i, 1)` for every `$i` (6 ms for 4,000
rows, 59 ms for 16,000), and a string that gets longer piece by piece with `concat` (4 and 28 ms).

After 0.4.0, more kinds of reports were measured. Processor time in ms for a shop with 4,000 and 16,000 orders and a tenth as many customers and
products, without the time to read the document (12 and 35 ms):

| | 4,000 orders in 0.4.0 | now | 16,000 orders in 0.4.0 | now |
|---|---|---|---|---|
| `//order[@cust = $c/@id][1]` for every customer | 726 | 8.5 | 13,286 | 26 |
| `@sum div sum(../order/@sum)` for every order | 6,032 | 7.4 | 97,998 | 18 |
| `count(//order[line[@product = $p/@id]])` for every product | 1,316 | 15 | 21,904 | 52 |
| `$json?*[?id = $o/@id]?sum` for every order | 6,315 | 7.2 | 116,199 | 43 |
| `count(preceding-sibling::h1), count(preceding-sibling::h2)` for every paragraph | 983 | 3.4 | 16,155 | 4.2 |
| `count(preceding-sibling::order[@paid = "yes"])` for every order | 2,148 | 109 | 34,087 | 1,748 |

The last one still grows with the square. So do shares of a group that a variable names, as in
`let $g := $o/@st return $o/@n div sum($d//order[@st = $g]/@n)`, unless the sum is in a function with a parameter for the group, and loops over more
elements in turn than indexes are remembered for (ADR 0029). In return, expressions that are evaluated very often for a few nodes take a little longer:
`count($d/a)` with three `a` takes 0.7 instead of 0.5 microseconds.

Predicates and conditions that ask for nodes, such as `/a/b[following-sibling::b]`, `xsl:if test="following-sibling::b"` and patterns with
such predicates, need their first node only since 0.4.0. With 40,000 `b` they take 0.2 s, and took more than 50 s before.

Accumulators whose value is a sequence that gets longer with each node still take time with the square of the input: the value is kept for every
node, so that each step copies it. A parameter of `xsl:iterate` or a map does not have this problem.

A program of a release is built with `--profile dist`, which optimizes over the borders of all crates. The stylesheets above
take 3 to 10% less time with it than with `--release`.

### Steps

The expressions of the last section take fewer steps than in 0.2.0, except `fold-left`. Otherwise the number of steps (ADR 0014) has not changed for results that are trees. XPath gains less from this: most expressions on documents are up to 30% faster,
`sum(for $i in 1 to 100000 ...)` is about 5% slower.

## Parsing, transformations and WebAssembly (2026-12-19)

Side by side with version 0.1.0, best of many runs, three times in alternation. 20,000 orders (2 MB):

| Benchmark | Before | After |
|---|---|---|
| parse | 47 ms | 33 ms |
| `shallow-copy`, document in memory | 90 ms | 68 ms |
| the same, streamed with reading | 200 ms | 151 ms |
| groups with sums, document in memory | 127 ms | 108 ms |
| the same, streamed with reading | 261 ms | 199 ms |

What changed: small trees have no tables for their names, the parser remembers what names stand for in a scope and looks
for doubles in short lists, plain ASCII is checked and written in runs, and rules applied to children share their context.
Above fixed sizes everything still uses tables with random keys, so that a document cannot make the work quadratic.

`fn:key` returns its nodes without copying them. Grouping with keys (the Muenchian method), where 60,000 items have 50 keys, went
from 1,157 to 285 ms.

The module for JavaScript is compiled for speed (`opt-level = 3`) and not for size: 7.7 instead of 6.0 MB, 2.9 instead of 2.5 MB
with gzip. Together with the rest, for 3.8 MB in Node.js 26:

| Work | Before | After |
|---|---|---|
| parse | 126 ms | 62 ms |
| copy, document in memory | 386 ms | 220 ms |
| copy, streamed | 600 ms | 349 ms |

### Other processors

Measured on 2026-12-20, with the code of 0.3.0: Nimloth with `lto = "fat"` and `codegen-units = 1`, libxml2 and libxslt 1.1.45 through lxml 6.2.1, and the
processors in Java 21 (Xerces, Xalan) after warming up. Best times in ms of two or three rounds, one processor after the other. Other programs
were running, and single values varied by up to a factor of two, so only large differences mean something. Processors for XSLT 3.0 were not measured.

XPath 1.0 on 60,000 orders (6 MB) that are parsed before:

| Task | Nimloth | libxml2 | Java |
|---|---|---|---|
| parse | 49 | 108 | 46 |
| `count(//order)` | 5 | 11 | 47 |
| `count(//order[@day > 300])` | 18 | 78 | 58 |
| `sum(//order/@day)` | 24 | 45 | 108 |
| `count(//order[customer = 'Customer 7'])` | 21 | 90 | 49 |
| `count(//item/ancestor::*)` | 21 | 2,887 | 16,477 |
| `count(//order[position() mod 2 = 0]/item)` | 75 | 75 | 96 |
| `string(//order[@id='o59000']/customer)` | 24 | 160 | 91 |
| `count(//order/following-sibling::order[1])` | 16 | 3,233 | 86 |
| `count(//*[contains(., '12.5')])` | 68 | 272 | 104 |

Stylesheets of XSLT 1.0, with parsing and serialization. The first three are for the 6 MB, the others, which are those of "Stylesheets" above, for
2 MB:

| Stylesheet | Nimloth | libxslt | Java |
|---|---|---|---|
| copy without `item` | 186 | 373 | 94 |
| groups with keys | 271 | 1,185 | 106 |
| sorted HTML table | 470 | 528 | 250 |
| `identity` | 59 | 84 | 24 |
| `table` | 117 | 126 | 59 |
| `rules` | 89 | 138 | 25 |
| `keys` | 70 | 161 | 25 |
| `recursion` | 55 | 50 | 18 |

Work that has an index now (ADR 0029), with 4,000 rows; stylesheets with parsing:

| Task | Nimloth | libxml2, libxslt | Java |
|---|---|---|---|
| `count(/r/o[not(@g = preceding-sibling::o/@g)])` | 2.9 | 384 | 16 |
| `count(/r/o[@g = following-sibling::o/@g])` | 5.6 | 344 | 33 |
| `count(preceding::c)` for every row | 4.3 | 284 | 55 |
| `count(following-sibling::o)` for every row | 4.6 | 64 | 27 |
| `/r/o[$i]` for every `$i` | 8.2 | 1,595 | 51 |
| 400 rules such as `o[@v = 17]` | 7.4 | 289 | 59 |
| 400 rules such as `o[@z17]` | 6.8 | 168 | 43 |

Nimloth is the fastest with expressions, or as fast, and with work that has an index. Java compiles stylesheets to machine code and needs a third to
half of the time for ordinary ones, in 0.2.0 it was a fourth to a sixth. Its first run in a process takes about 260 ms for `identity` and `table`.

## Early exit and positional windows (milestone 8)

Side by side with the previous commit (same machine, release build):

| Benchmark | Before | After |
|---|---|---|
| `exists(//book[@price > 50])` | 5.58 ms | 3.0 µs |
| `if (//book[author = 'Author 7']/title) then 1 else 0` | 5.63 ms | 6.0 µs |
| `empty(//book[title = 'none'])` (no match: full scan) | 5.70 ms | 5.70 ms |

`exists`, `empty`, `boolean`, `not` and effective boolean values of paths
made of axis steps with position-independent predicates search depth first
and stop at the first node (`eval/path.rs`, `nonempty_path`). A leading
`[position() op N]` predicate with a numeric constant slices the axis
iterator instead of materializing it (`position_window`). Both are covered by
equivalence tests against the general evaluation
(`tests/integration/tests/paths.rs`).

### Prefixes of paths

Side by side with the previous commit:

| Benchmark | Before | After |
|---|---|---|
| `(//book/title)[1]` | 1.45 ms | 0.9 µs |
| `head(//book[@price > 50])` | 3.21 ms | 1.9 µs |
| `(//book)[position() < 10]/@id` | 2.18 ms | 3.7 µs |

The visitor (`visit_steps`) keeps document order and visits no node twice:
nested context nodes are skipped before a descendant step, and where a child
step would interleave the children of nested nodes it gives up and the path
is evaluated normally.

## Initial baseline (2026-12-15, Windows, release build)

Workload: generated library with 10,000 books (855 KB).

| Benchmark | Median |
|---|---|
| parse document | 17.1 ms |
| compile `//book[@price > 50]/title` | 4.5 µs |
| `count(//book)` | 4.8 ms |
| `//book[@price > 50]/title` | 8.7 ms |
| `sum(//book/@price)` | 8.6 ms |
| `(//book)[last()]/@id` | 5.1 ms |
| `//book[author = 'Author 7'][1]` | 8.2 ms |
| `count(//title/ancestor::*)` | 7.0 ms |
| `distinct-values(//author)` | 7.3 ms |
| `sum(for $i in 1 to 100000 return $i * $i mod 7)` | 36.9 ms |

## Joins (2026-12-17)

5,000 orders joined with 1,000 customers by `$o/@cust = $c/@id`, whole run of `nimloth xquery` with parsing, side by side
with the previous commit. With 80,000 orders and 16,000 customers (256 times the pairs) the new times are 0.3 to 2.6 s.

| Query | Before | After |
|---|---|---|
| `for … for … where … return` | 0.09 s | 0.09 s |
| the same with `order by` | 4.3 s | 0.14 s |
| the same with `let` before `where` | 4.9 s | 0.12 s |
| the same with `and` in `where` | 4.4 s | 0.12 s |
| the same with `group by` | 4.1 s | 0.13 s |
| `for … in $customers where …` | 3.3 s | 0.12 s |
| `$customers[@id = $o/@cust]` | 2.9 s | 0.12 s |
| `/shop/cust[@id = $o/@cust and name]` | 3.9 s | 0.12 s |
| `for $c at $p in …` | 5.8 s | 0.07 s |
| `/shop/order[some $c in /shop/cust satisfies $c/@id = @cust]` | 3.4 s | 0.06 s |
| `$c as element(cust)` with `order by` | 5.9 s | 0.08 s |
| customers in 100 groups, `/shop/region/cust`, with `order by` | 8.2 s | 0.7 s |
| `/shop/region/cust[@id = $o/@cust]/name` | 12.1 s | 0.6 s |

Typed keys and bounds, with 5,000 orders and 1,000 rates, and the new time with 80,000 and 16,000:

| Query | Before | After | 256 times the pairs |
|---|---|---|---|
| `xs:integer($r/@id) = xs:integer($o/@cust)` | 6.8 s | 0.04 s | 0.5 s |
| `xs:date($r/@since) eq xs:date($o/@date)` | 9.0 s | 0.08 s | 1.3 s |
| `number($r/@from) <= number($o/@day) and number($r/@to) > number($o/@day)` | 15.9 s | 0.10 s | 1.4 s |
| `$rates[xs:integer(@from) le $d and $d lt xs:integer(@to)]` | 4.0 s | 0.05 s | 0.6 s |
| `some $r in /shop/rate satisfies (… <= … and … > …)` | 5.4 s | 0.07 s | 0.9 s |
| `count(/shop/rate[xs:integer(@from) < $d])` for 1,000 orders | 1.0 s | 0.04 s | 0.5 s |

The same with keys of a union type that are integers, decimals and doubles, with validation:

| Query | Before | After | 256 times the pairs |
|---|---|---|---|
| `$r/@id = $o/@cust` | 8.5 s | 0.2 s | 1.1 s |
| `$r/@from <= $o/@day and $r/@to > $o/@day` | 13.8 s | 0.2 s | 1.7 s |
| `(for $r in /shop/rate where $r/@from > $d return $r)[1]` | 8.1 s | 0.2 s | 1.4 s |

Other forms, with 6,000 items on both sides:

| Query | Before | After |
|---|---|---|
| `let $id := $k/@id where $id = $o/@c` | 33.3 s | 0.14 s |
| `where $k/@id = $o/@c or $k/z = $o/@d` | over 40 s | 0.17 s |
| `where concat($k/@id, '\|', $k/z) = concat($o/@c, '\|', $o/@c)` | over 40 s | 0.21 s |
| `where $k/@id/string() = $o/@c/string()` | 38.9 s | 0.14 s |
| `every $k in /r/k satisfies not($k/@id = $o/@c)` | 27.4 s | 0.11 s |
| `for $v in distinct-values(/r/k/@id) where $v = $o/@c` | 30.4 s | 0.11 s |
| `/r/k[@id = $o/@c][1]` | 36.6 s | 0.12 s |
| `/r/o[@c = /r/k/@id]` | 16.6 s | 0.09 s |
| `/r/o[@c = max(/r/k/xs:integer(@id))]` | 15.3 s | 0.14 s |

What needs all pairs still takes its time, such as sorting all rates below a bound for every order.

Other work did not change measurably (parsing, transformations, grouping, validation).

`lto = "fat"` with one codegen unit makes whole runs 7 to 16 % faster, but building takes much longer. Since 0.3.0 the
programs of releases are built like this (`--profile dist`).

## Known opportunities (unmeasured — investigate before changing)

- Eager sequences: `for` and `subsequence` over paths materialize their input.