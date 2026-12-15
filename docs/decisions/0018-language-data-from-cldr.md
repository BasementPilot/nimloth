# 0018 — Names and number words from the Unicode CLDR

Status: accepted

## Context

`fn:format-integer`, `fn:format-date`, `fn:format-dateTime` and
`fn:format-time` take a language (F&O 3.1 §4.6 and §9.8). Before, only English
was supported. F&O leaves the languages, and the meaning of the text in
parentheses of a format modifier, to the implementation.

## Decision

- `pegnix-unicode-gen --languages` reads the names of months, days, halves of
  the day and eras and the number rules (RBNF, UTS #35 Part 3) of German,
  English, Spanish, French and Italian from a release of the CLDR (49). The
  generated `crates/pegnix-functions/src/languages/table.rs` is committed, the
  release is not.
- The rules are not translated to code, but interpreted by a small engine
  (`languages/mod.rs`). The generator refuses syntax that the engine does not
  know. Another language needs an entry in the generator, and its plural rules
  in `Language::plural` if they differ.
- A language is found by the primary subtag: `de-AT` is `de`. Regional
  forms ("Jänner") are not supported.
- Text in parentheses: `%spellout-ordinal-feminine` names a rule set of the CLDR
  as F&O suggests, and `-er` chooses the form whose word for 1 ends in `er`
  (`erster`, so `zweiter` for 2). What matches nothing is ignored, as F&O asks.
  In digits, the form of the same name is used (`2.ª`).
- Soft hyphens in the words are removed: `w` is not typesetting.
- Names that are too wide are replaced by the longest abbreviation of the CLDR
  that fits both widths, without the point; without one, they are cut.
- English words without a named rule set still come from code, because it knows
  larger numbers (below 10^21) than the CLDR (below 10^18). A test compares both.
- Languages without data: `format-integer` uses the default language, English;
  the functions for dates do so with the prefix `[Language: en]`.

## Consequences

- The table has about 2,000 lines.
- Some words follow choices of the CLDR that others would make differently, such
  as `einhunderteins` and `vingt-et-un` (the spelling of 1990).
