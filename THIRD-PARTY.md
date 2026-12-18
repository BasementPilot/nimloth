# Third-party material

Nimloth has no third-party dependencies and contains no third-party code. Some
files are generated from, or follow, data that others publish. If you
distribute Nimloth, also as part of a program, keep these notices.

## Unicode data

`crates/nimloth-functions/src/unicode/tables.rs` (Unicode Character Database
18.0.0), `crates/nimloth-functions/src/unicode/ducet.rs` (Default Unicode
Collation Element Table 18.0.0),
`crates/nimloth-functions/src/unicode/tailorings.rs` (Common Locale Data
Repository 49 and Unicode Character Database 18.0.0) and
`crates/nimloth-functions/src/languages/table.rs` (Common Locale Data
Repository 49) are generated from data files of Unicode, Inc.

Copyright (c) 1991-2026 Unicode, Inc. Unicode License V3:
[LICENSES/Unicode-3.0.txt](LICENSES/Unicode-3.0.txt)

The tables in `crates/nimloth-xml/src/encodings/mod.rs` follow the mapping files of
Unicode, Inc. for ISO 8859 and other character sets, under the same license.

## Encoding Standard

`crates/nimloth-xml/src/encodings/tables.rs` is generated from the indexes of the
Encoding Standard, <https://encoding.spec.whatwg.org/>.

Copyright (c) WHATWG (Apple, Google, Mozilla, Microsoft). BSD 3-Clause License:
[LICENSES/WHATWG.txt](LICENSES/WHATWG.txt)

## W3C schemas

These files include material copied from or derived from W3C documents, changed
to the form that Nimloth needs:

- `crates/nimloth-xsd/src/schemas.xsd`: W3C XML Schema Definition Language (XSD)
  1.1 Part 1: Structures, <https://www.w3.org/TR/2012/REC-xmlschema11-1-20120405/>,
  and Part 2: Datatypes, <https://www.w3.org/TR/2012/REC-xmlschema11-2-20120405/>.
  Copyright (c) 2012 World Wide Web Consortium.
- `crates/nimloth-xsd/src/functions.xsd`: XPath and XQuery Functions and
  Operators 3.1, <https://www.w3.org/TR/2017/REC-xpath-functions-31-20170321/>.
  Copyright (c) 2017 World Wide Web Consortium.
- `crates/nimloth-xsd/src/xml.xsd` follows the schema document for the XML
  namespace, <https://www.w3.org/2001/xml.xsd>.
  Copyright (c) 2009 World Wide Web Consortium.

W3C Software and Document License: [LICENSES/W3C.txt](LICENSES/W3C.txt)

## Time zones

`crates/nimloth-functions/src/zones/table.rs` is generated from the IANA time
zone database, which is in the public domain.

## Not part of this repository

The W3C test suites are downloaded separately and have licenses of their own.
