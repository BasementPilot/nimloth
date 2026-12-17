# Expected error codes that XSLT 3.0 does not give for the situation (15 tests)

Repository: `w3c/xslt30-test`

---

While running the suite at commit `fddf1cf`, I found 15 tests whose expected error code does
not match the XSLT 3.0 Recommendation. In each of them the processor is right to raise
an error; only the code differs.

### Codes that only XSLT 2.0 has

These codes are no longer in XSLT 3.0. The tests apply to `XSLT20+` (the last one to `XSLT30+`),
so I suggest that the first five accept both codes with `any-of`.

| Test | Test set | Expected | XSLT 3.0 |
|---|---|---|---|
| `error-0720a`, `error-0720b`, `error-0720c`, `error-0720d` | `misc/error` | `XTSE0720` | `XTDE0640` |
| `error-0600a` | `misc/error` | `XTTE0600` | `XTTE0590` |
| `extension-functions-0105` | `fn/extension-functions` | `XTSE0800` | `XTSE0085` |

- **`error-0720a` to `d`**: §9.11 says that self-reference among attribute sets was a static error
  before, and that a processor can now report it during analysis under the general
  provision for dynamic errors. The code is `XTDE0640`. `attribute-set-0106a` already has the
  comment "error XTSE0720 was dropped in XSLT 3.0".
- **`error-0600a`**: the parameter has `as="xs:integer" select="3.5"`. By §9.2.1 the default value is
  used as the supplied value, and `XTTE0590` is the error if its conversion fails.
- **`extension-functions-0105`**: §24 gives `XTSE0085` for a reserved namespace in the name of an extension
  instruction and in `extension-element-prefixes`.

### Codes for another situation

| Test | Test set | Expected | XSLT 3.0 |
|---|---|---|---|
| `error-0610d` | `misc/error` | `XTDE0700` | `XTDE0050` |
| `static-012` | `attr/static` | `XTDE0700` | `XTDE0050` |
| `static-013` | `attr/static` | `XTDE0050` | `XTTE0590` |
| `validation-0006` | `attr/validation` | `XTTE1555` | `XTTE1540` |
| `validation-1702` | `attr/validation` | `XTTE1510` | `XTTE1515` |
| `evaluate-042` | `insn/evaluate` | `XPST0008` | `XTDE3160` |
| `import-schema-203` | `decl/import-schema` | `XXXX9999` | `XTSE0220` |

- **`error-0610d`, `static-012`**: a stylesheet parameter that is implicitly mandatory gets no value.
  `XTDE0050` (§2.3.2) covers "explicitly or implicitly mandatory" stylesheet parameters;
  `XTDE0700` (§9.2.2) is about the parameters of templates. Both tests point to
  [Bug 28355](https://www.w3.org/Bugs/Public/show_bug.cgi?id=28355), and its last comments came to the
  same result: the description of `XTDE0050` was changed to include implicitly mandatory stylesheet
  parameters. The tests still have the code from the first comments.
- **`static-013`**: the parameter does have a default value, `xs:date('2014-03-03')`, but the type is
  `xs:integer`. So it is not implicitly mandatory, and the failing conversion is `XTTE0590` (§9.2.1).
  It looks as if the change to `XTDE0050` was meant for `static-012`.
- **`validation-0006`**: `<xsl:attribute … type="xs:integer"/>` with an empty value. That is
  `XTTE1540` (§25.4.1.2). `XTTE1555` is for the constraints of document nodes (§25.4.2).
- **`validation-1702`**: the stylesheet runs with `validation="lax"`, for which §25.4.1 has `XTTE1515`.
  `XTTE1510` is for `strict` and is right in `validation-1701`.
- **`evaluate-042`**: a static error in the target expression is `XTDE3160` (§10.4), as
  in the other tests of the set.
- **`import-schema-203`**: `XXXX9999` looks like a placeholder. The schema document has another target
  namespace than the `namespace` attribute says, so the synthetic schema document of
  §3.15 is in error: `XTSE0220`.

### Stylesheets with a mistake: `package-021err`, `package-022err`

Here the expected `XTSE3050` is right, but processors have to stop before they reach it, with
`XTSE0020`. It seems that the change of 2020-02-18 ("function arity must be given in accept/expose") also
reached places where no arity is permitted:

- `package-021err-used.xsl`: `<xsl:function name="me:function1#0" …>` and `me:function2#0`. The names
  should have no `#0`.
- `package-022err-includeC.xsl`: `<xsl:accept component="function#0" names="pkg:function1" …>`, four
  times. The arity should be in `names`: `component="function" names="pkg:function1#0"`.

With these corrections I get `XTSE3050` for both tests.

I can prepare a pull request if you agree with the changes.
