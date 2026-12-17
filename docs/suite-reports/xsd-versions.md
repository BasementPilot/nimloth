# Expected results that only hold for XSD 1.0, or contradict XSD 1.1 (107 test groups)

Repository: `w3c/xsdtests`

---

Running the suite (commit `7bc3365`) with an XSD 1.1 processor, I found test groups whose expected
results apply to both versions, but only hold for XSD 1.0. I suggest giving them a version, as many
other tests have:

```xml
<expected validity="valid" version="1.0"/>
<expected validity="invalid" version="1.1"/>
```

### 1. A restriction declares what the base type allows through a strict wildcard (100 groups)

In these schemas a complex type restricts another one and declares a local element or attribute. In the base
type it is only matched by a wildcard with `processContents="strict"`, and the schema has
no global declaration of that name. `ctG001` is a small example: the base type has `<xs:any/>`, the
restriction `<xs:element name="myElement" type="xs:string"/>`.

By XSD 1.1 Part 1, §3.4.6.4 clause 2 (for attributes §3.4.6.3 clause 3), the *default binding* of the
item in the base type must *subsume* that in the restriction. In the base type it is the keyword
*strict*, as the item has no governing declaration. *strict* subsumes only *strict*, not a declaration.
So the schemas are valid in XSD 1.0 and invalid in XSD 1.1.

This was already the result of [Bug 4067](https://www.w3.org/Bugs/Public/show_bug.cgi?id=4067) for `ctG001` and
`ctG007` to `ctG011`: comment 2 keeps the expected result for 1.0 and notes "that in 1.1 the schema will be
invalid". The metadata only has the first half.

**98 groups in `msMeta`.** The schema tests need the two results above. Their instance tests expect
`valid` and could get `version="1.0"`, as there is no valid schema in 1.1.

`ComplexType_w3c.xml` (34):

`ctD029`, `ctD030`, `ctD031`, `ctD032`, `ctD035`, `ctG001`, `ctG007`, `ctG008`, `ctG009`,
`ctG010`, `ctG011`, `ctG019`, `ctG020`, `ctG021`, `ctG022`, `ctG031`, `ctG032`, `ctG033`,
`ctG034`, `ctG043`, `ctG044`, `ctG045`, `ctG046`, `ctG049`, `ctG055`, `ctG056`, `ctG057`,
`ctG058`, `ctG060`, `ctG066`, `ctG067`, `ctG068`, `ctG069`, `ctO003`

`Particles_w3c.xml` (64):

`particlesHa020`, `particlesHa022`, `particlesHa070`, `particlesHa080`, `particlesHa084`,
`particlesHa100`, `particlesJa001`, `particlesJa002`, `particlesJa004`, `particlesJa005`,
`particlesJa007`, `particlesJa008`, `particlesJa009`, `particlesJa010`, `particlesJa011`,
`particlesJb002`, `particlesJb003`, `particlesJb004`, `particlesJb008`, `particlesJb011`,
`particlesJb013`, `particlesJb015`, `particlesJb016`, `particlesJc001`, `particlesJc002`,
`particlesJc004`, `particlesJc005`, `particlesJc007`, `particlesJc008`, `particlesJc009`,
`particlesJc010`, `particlesJc011`, `particlesJd001`, `particlesJd002`, `particlesJd003`,
`particlesJd004`, `particlesJd008`, `particlesJd010`, `particlesJd011`, `particlesJd013`,
`particlesJd015`, `particlesJd016`, `particlesJu001`, `particlesP002`, `particlesQ001`,
`particlesQ002`, `particlesQ003`, `particlesQ004`, `particlesQ005`, `particlesQ007`,
`particlesQ011`, `particlesQ013`, `particlesQ024`, `particlesR001`, `particlesR002`,
`particlesR003`, `particlesR004`, `particlesR005`, `particlesR007`, `particlesR008`,
`particlesR009`, `particlesR011`, `particlesR012`, `particlesR013`

**2 groups in `ibmMeta`** are marked `version="1.1"` themselves: `assert_029` (`assert.testSet`) and
`targetNamespace_005` (`targetNamespace.testSet`). They test something else, so it seems better to correct the
schemas `ns5.xsd` and `tns5.xsd`: with `<xs:anyAttribute processContents="lax"/>` in `TEST_TYPE`, I get
the expected results for the schemas and for all three documents.

### 2. Single tests

| Group | File | Expected | XSD 1.1 |
|---|---|---|---|
| `disallowedsubst00503m3`, `…m4`, `…m5` | `sunMeta/ElemDecl.testSet` | valid | invalid |
| `particlesK006` | `msMeta/Particles_w3c.xml` | invalid | valid |
| `particlesZ033_g` | `msMeta/Particles_w3c.xml` | invalid | valid |
| `s3_4_2_4si03` | `ibmMeta/defaultAttributesApply.testSet` | invalid | valid |
| `annotF001` | `msMeta/Annotations_w3c.xml` | invalid | valid |

- **`disallowedsubst00503m3` to `m5`**: the type of the head of a substitution group has `block="restriction"`
  (or a set that contains it), and the type of a member is a restriction of it. By §3.3.6.1 clause 4 the
  type of the member must be *validly substitutable* for that of the head, and in 1.1 this term includes
  the {prohibited substitutions} of the type (§3.3.4.2). So the schema itself is in error. The
  instance tests `Negative` could get `version="1.0"`.
- **`particlesK006`**: the base type has an `xs:all` with `minOccurs="0"`, the restriction a
  sequence with an optional `a1`. Everything that the restriction accepts (nothing, or one `a1`) is
  accepted by the base type, and that is what §3.4.6.4 asks for. The rules of 1.0 for pairs of particles
  are gone.
- **`particlesZ033_g`**: in the content of `e4`, the element `m1` competes with an `xs:any`. Since
  1.1 only two elements or two wildcards must not compete (§3.8.6.4).
- **`s3_4_2_4si03`**: two attribute groups refer to each other. The group is marked `version="1.1"`, but
  §3.6.2.1 of 1.1 says "Circular reference is not disallowed". The expected result should be `valid`.
- **`annotF001`**: an `xs:documentation` with `xml:lang=""`. The
  [schema for the XML namespace](https://www.w3.org/2001/xml.xsd) permits the empty string, so this
  does not depend on the version of XSD.

I can prepare a pull request if you agree.
