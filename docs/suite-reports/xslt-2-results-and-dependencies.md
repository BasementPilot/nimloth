# Tests whose expected result cannot be reached, or depends on an undeclared condition

Repository: `w3c/xslt30-test`

---

The following tests (suite at commit `fddf1cf`) cannot give the expected result on a
conforming processor, or only under a condition that the catalog does not declare.

### Small corrections of the stylesheet

- **`accumulator-038`** (`decl/accumulator`): the transformation starts with the template `main`, but the
  stylesheet is an `xsl:package` and the template has no `visibility`, so it is private
  (§3.5.3.1). By §2.3.4 that is `XTDE0040`, not the expected `XPTY0004`. `accumulator-031` had the same
  problem and was corrected on 2023-03-06 ("Make main template public"). With `visibility="public"` I get
  `XPTY0004`.
- **`accumulator-073`** (`decl/accumulator`): `<xsl:mode on-no-match="shallow-copy"/>` has no
  `use-accumulators`, so the accumulator is not applicable to the source document, nor to the copy
  that `xsl:copy-of` makes with `copy-accumulators="yes"` (§18.2.2). The call of `accumulator-before` is
  `XTDE3362` (§18.2.5). This is the same rule as in #50, for which `copy-3002` was changed. With
  `use-accumulators="#all"` on the mode I get the expected result.

### Conditions that the catalog does not declare

- **`date-094e`, `date-094f`, `date-095e`, `date-095f`** (`type/date`) expect `FODT0001` for the years
  4294967297 and -4294967297. Their descriptions say that they assume that no processor supports
  these years, but XSD 1.1 Part 2 §5.4 only sets a minimum, and F&O 3.1 §19.2 raises the error
  only if the value cannot be represented. I suggest `any-of` with the date as second
  result.
- **`merge-097`** (`insn/merge`): as the comment in the catalog says, the test relies on collection
  URIs in the format of Saxon (`?select=`). A collection that is declared in an environment of the catalog
  would make it portable.
- **`docbook-001`** (`misc/docbook`): `chunker.xsl` ends with `xsl:message terminate="yes"` unless the
  processor has `exsl:document`, `saxon:output` or `redirect:write`. No dependency says so.
- **`error-1160a`** (`misc/error`) reads `http://www.w3.org/2005/11/schema-for-xslt20.xsd`. Without access to the
  network the error is that of a missing document. A local file would avoid that.
- **`date-064`** (`type/date`) expects `Am` and `Pm` for `[PNn,3-3]`. The output for the component `P` is
  implementation-defined (F&O 3.1 §9.8.4.7). If the full name is `Am`, the rules for names in §9.8.4.3
  pad it with a space to the minimum width of 3, and the comparison fails.

### Two questions

- **`base-uri-052`** (`fn/base-uri`): a comment in the catalog quotes the rule of XInclude that an
  existing `xml:base` is replaced, and says that Xerces does not seem to do this. The last assertion
  expects the result of Xerces, `fn/base-uri/dir5/data.xml`. With the replacement it is
  `fn/base-uri/dir/dir5/data.xml`, as `dir5/data.xml` is relative to `dir/data2.xml`. Could the test
  accept both?
- **`evaluate-048`** (`insn/evaluate`): the test permits that `document()` is not available in
  `xsl:evaluate`, with `XTDE3160`. But if `function-lookup` then returns an empty sequence, calling it
  is the type error `XPTY0004`, and nothing is wrong with the expression statically. Should `XPTY0004`
  be a third result?

I can prepare a pull request for those that you agree with.
