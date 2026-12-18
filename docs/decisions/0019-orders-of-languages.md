# 0019 — Orders of languages from the rules of the CLDR

Status: accepted

## Context

ADR 0016 gave UCA collations the order of the default table. Swedish, Czech,
Japanese, Chinese and many other languages sort differently. The Unicode CLDR
has rules for them, written as changes of that table, and UTS #35 Part 5 says
what they mean. F&O asks for them with the parameters `lang` and `reorder`.

## Decision

- `nimloth-unicode-gen --collations` turns the files `collation/*.xml` of the
  CLDR into `crates/nimloth-functions/src/unicode/tailorings.rs`: the text of the
  rules without comments, the usual kind of order of each language, and the
  first weight of each script. Only this file is committed.
- `tailoring.rs` compiles the rules of a language when it is first used, and
  keeps them. This takes less than a tenth of a second for the longest, those of
  Chinese. Compiled tables would be several times as large as the rules.
- The rules apply to the DUCET, not to the CLDR's own root table. Both were
  compared: the weights are in the same order.
- Weights have 64 bits: the weight of the table, and a place among those that
  rules put between it and the next. In sort keys the place is a second
  character above all others, and only there if it is not 0, so that the
  keys of other strings stay as they were.
- `reorder` moves the ranges of weights of scripts when a key is made. What a
  rule puts before the first letter of a script belongs to that script.
- Settings in the rules (backwards accents in `fr-CA`, uppercase first in `da`,
  ignored punctuation in `th`, the order of scripts) are defaults. Parameters
  of the URI override them, wherever `lang` stands.
- `lang` accepts a language tag with the extension `-u-co-` for another kind of
  order: `de-u-co-phonebk`, `es-u-co-trad`, `zh-u-co-stroke`. A language that the
  CLDR does not know has the order of the table, and is not supported in the
  sense of `fallback=no` (`FOCH0002`).

## Consequences

- The library grows by about 0.9 MB, mostly lists of ideographs.
- The order of the table was checked with the test files of the CLDR
  (`CollationTest_CLDR_*_SHORT.txt`, 420,310 pairs) without differences.
- The rules were compared with ICU 78 (CLDR 48) for 166 languages and kinds, on
  5,000 random pairs each. The differences come from rules that changed between
  the versions (Breton, German `eor`, the order of ideographs), from drafts that ICU leaves out
  (Dzongkha, Walser), from marks after ignored punctuation, which ICU compares in
  a few cases although UTS #10 ignores them, and from one pair that ICU compares
  differently depending on its normalization. Neither check is part of the test
  suite, which needs nothing outside of the repository.
