# 0017 — IANA time zones for formatting

Status: accepted

## Context

The `$place` argument of `fn:format-dateTime`, `fn:format-date` and
`fn:format-time` can name an IANA time zone or a country (F&O 3.1 §9.8.4.6 and
§9.8.4.8). Before, names of zones raised `nmlt:NMLT0002`.

## Decision

- `nimloth-unicode-gen --zones` compiles `tzdata.zi` of a tzdb release (2026f)
  as `zic` does, into the times of changes and, for zones that change their
  clocks every year from now on, rules for later years. The generated
  `crates/nimloth-functions/src/zones/table.rs` is committed, the release is
  not. The data of the system is not used, so that results do not depend on it.
- A zone adjusts the value to its offset at that time, as
  `fn:adjust-dateTime-to-timezone` does. A value without a timezone is
  therefore taken as local time of the zone, and gets its offset. If clocks
  show a time twice, the first one counts; a time they skip gets the offset
  that held before. For `xs:date` the start of the day counts.
- For `xs:time` the zone's present standard time is used: F&O allows daylight
  saving time only for values with a date.
- Offsets before standard time was introduced have seconds and are rounded to
  minutes. Offsets of more than 14 hours (near the date line in the 19th
  century) do not exist in XDM; the next possible one of the zone is used.
- `[ZN]` gives the abbreviation of the zone. A country (`us`) does not adjust
  the value, but names its offset, if a zone of the country has it then.
  Abbreviations that only repeat the offset (`+03`) are no names: the format
  `+01:01` is used, as without any name.
- Names are found without regard to case. `GB` and `NZ`, which are zones and
  countries, are countries.
- Unknown places are ignored, since F&O then asks for the default place, which
  is none in Nimloth.

## Consequences

- The table has about 19,000 lines. Updates of the database need a new
  version of Nimloth.
- The table was compared with `to2050.tzs` of the release (made by `zdump`
  from the output of `zic`) through `fn:format-dateTime`: directly before and
  after every change until 2050 in every zone, without differences.
