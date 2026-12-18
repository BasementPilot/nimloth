//! Parts of the function library that other languages use directly.

use nimloth_xdm::{Item, Node, Result, Sequence, WorkBudget, namespaces};
use nimloth_xml::{Normalization, OutputParams};

use crate::context::FunctionContext;
use crate::format::numbering::{Style, format_unsigned, primary_token};
use crate::languages;
use crate::regex::Regex;
use crate::unicode::{NormalizationForm, normalize};

/// Formats a number given by its decimal digits as `fn:format-integer`
/// does with the primary format token `token`. An unknown token counts as
/// `1`, and an unknown language as English, so give the default language
/// where none is wanted. `ordinal` is the form of an
/// ordinal number; `""` is the usual one.
pub fn format_numeral(digits: &str, token: &str, language: &str, ordinal: Option<&str>) -> Result<String> {
    let numbering = primary_token(token)?;
    let language = languages::default(language);
    let variant = ordinal.filter(|o| !o.is_empty());
    Ok(format_unsigned(digits, &numbering, Style { language, ordinal: ordinal.is_some(), variant }))
}

/// A match of a regular expression.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegexMatch {
    /// The characters before the match, after the one before it.
    pub before: String,
    /// The matching text, and that of the groups; `""` for groups that
    /// matched nothing.
    pub groups: Vec<String>,
}

/// Finds all matches of a regular expression. The second part of the
/// result is the text after the last one. As opposed to `fn:replace`, the
/// expression may match an empty string.
///
/// # Errors
///
/// `FORX0001` and `FORX0002` for invalid flags and expressions.
pub fn find_matches(input: &str, pattern: &str, flags: &str, budget: &WorkBudget) -> Result<(Vec<RegexMatch>, String)> {
    let regex = Regex::new(pattern, flags, budget)?;
    let input: Vec<char> = input.chars().collect();
    let text = |(from, to): (usize, usize)| input.get(from..to).unwrap_or_default().iter().collect::<String>();
    let mut out = Vec::new();
    let mut last = 0;
    for found in regex.find_all(&input, budget)? {
        let (start, end) = found.span();
        budget.spend_items(1 + regex.groups())?;
        let groups = (0..=regex.groups()).map(|g| found.group(g).map(text).unwrap_or_default()).collect();
        out.push(RegexMatch { before: text((last, start)), groups });
        last = end;
    }
    Ok((out, text((last, input.len()))))
}

/// The value of the serialization parameter `normalization-form`.
///
/// # Errors
///
/// `SESU0011` for unknown forms.
pub fn output_normalization(form: &str) -> Result<Option<Normalization>> {
    crate::builtins::serialize::normalization(form)
}

/// Reads serialization parameters from an element
/// `output:serialization-parameters`, which replace those in `params`.
/// Gives the names of the parameters that are there.
///
/// # Errors
///
/// `SEPM0016` to `SEPM0019` for invalid parameters.
pub fn read_output_parameters(element: &Node, params: &mut OutputParams) -> Result<Vec<String>> {
    let mut seen = crate::builtins::serialize::Seen::new();
    if let Some(form) = crate::builtins::serialize::from_element(element, params, &mut seen)? {
        params.normalization = output_normalization(&form)?;
    }
    let is_output = |uri: &Option<String>| uri.as_deref() == Some(namespaces::OUTPUT);
    Ok(seen.into_iter().filter(|(uri, _)| is_output(uri)).map(|(_, name)| name).collect())
}

/// Reads serialization parameters from a map, as `fn:serialize` does. Those
/// with an empty value leave what `params` has. Gives the names of the
/// parameters that are there.
///
/// # Errors
///
/// `XPTY0004` for values of wrong types, `SEPM0016` for invalid ones.
pub fn read_output_map(ctx: &dyn FunctionContext, map: &Sequence, params: &mut OutputParams) -> Result<Vec<String>> {
    if let Some(form) = crate::builtins::serialize::from_map(ctx, map, params)? {
        params.normalization = output_normalization(&form)?;
    }
    let Some(Item::Map(map)) = map.first() else { return Ok(Vec::new()) };
    Ok(map.entries().map(|(key, _)| key.string_value()).collect())
}

/// The value of an option of a function, converted to `ty` with the function
/// conversion rules (§1.5).
///
/// # Errors
///
/// `XPTY0004` if the conversion fails.
pub fn option_value(ctx: &dyn FunctionContext, options: &Sequence, name: &str, ty: &str) -> Result<Option<Sequence>> {
    crate::builtins::json::option(ctx, Some(options), name, ty)
}

/// Gives the serializer the Unicode normalization it needs for URIs.
pub fn complete_output(params: &mut OutputParams) {
    params.normalize_nfc = Some(|s| normalize(s, NormalizationForm::Nfc));
}

/// Whether the number words of a language are known.
pub fn knows_language(tag: &str) -> bool {
    languages::find(tag).is_some()
}
