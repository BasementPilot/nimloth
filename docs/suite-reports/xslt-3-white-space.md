# 17 tests: expected results with other white space than the stylesheets produce

Repository: `w3c/xslt30-test`

---

`admin/catalog-schema.xsd` defines `assert-xml` as a comparison of the canonical forms, "byte-for-byte", or with
`fn:deep-equal()`. Both see text nodes that consist of white space. For the
following tests (suite at commit `fddf1cf`) the expected result differs from the correct one only in
such text nodes, so they pass only with a comparison that ignores them.

### White space in the expected result that nothing produces

The expected result is indented, but the stylesheet writes no such text nodes: its own are stripped,
and the source has none at these places.

- `as-1303`, `as-1304` (`attr/as`)
- `attribute-set-1508`, `attribute-set-1509` (`decl/attribute-set`)
- `function-1701` (`decl/function`)
- `namespace-2606` (`type/namespace`)
- `type-0114` (`type/type`)

For example, `attribute-set-1508` has the source `<doc><foo>a</foo></doc>` and expects

```xml
<out><test color="green" text-decoration="underline"/>
  <foocopy color="green" text-decoration="underline" font-size="14pt">a</foocopy>
</out>
```

### White space missing in the expected result

The source, or `xsl:text` in the case of `type-functions-0401`, has white space that the stylesheet
copies to the result, as there is no `xsl:strip-space`.

- `use-package-170`, `use-package-171`, `use-package-172`, `use-package-173` (`decl/use-package`)
- `for-each-group-085` (`insn/for-each-group`)
- `accumulator-054` (`decl/accumulator`)
- `on-non-empty-004`, `on-non-empty-005` (`insn/on-non-empty`)
- `type-functions-0401` (`expr/type-functions`)

For example, `on-non-empty-004` copies this source with `<xsl:copy-of select="/*"/>`:

```xml
<doc>
	<item>a</item>
	<item>b</item>
	<item>c</item>
</doc>
```

and expects `<doc><item>a</item><item>b</item><item>c</item></doc>`.

### Indentation of the serializer

- `validation-0201` (`attr/validation`) compares the serialized result with `assert-serialization`, and
  the stylesheet has `indent="yes"`. Where a serializer adds white space is up to the implementation.
  `indent="no"` or assertions on the result would make the test portable.

Would you accept a pull request that corrects the expected results, or do you prefer to
document in the catalog schema that `assert-xml` ignores such text nodes?
