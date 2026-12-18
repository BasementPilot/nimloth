//! A tiny dependency-free argument parser.

/// A parsed command line: options with values, flags and positionals.
#[derive(Debug, Default)]
pub(crate) struct Parsed {
    pub options: Vec<(String, String)>,
    pub flags: Vec<String>,
    pub positionals: Vec<String>,
}

/// Option descriptions: canonical long name, aliases, and whether the
/// option takes a value.
pub(crate) struct Spec {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub takes_value: bool,
}

/// Parses `args` against `specs`. Supports `--name value`, `--name=value`,
/// `-x value`, and `--` to end option processing.
pub(crate) fn parse(args: &[String], specs: &[Spec]) -> Result<Parsed, String> {
    let mut parsed = Parsed::default();
    let mut iter = args.iter();
    let mut only_positionals = false;
    while let Some(arg) = iter.next() {
        // Options look like `-x` or `--name`; anything else starting with
        // '-' (such as the expression `-1 idiv 2`) is a positional argument.
        let looks_like_option = arg.starts_with("--")
            || (arg.starts_with('-') && arg.chars().nth(1).is_some_and(|c| c.is_ascii_alphabetic()));
        if only_positionals || arg == "-" || !looks_like_option {
            parsed.positionals.push(arg.clone());
            continue;
        }
        if arg == "--" {
            only_positionals = true;
            continue;
        }
        let (key, inline) = match arg.split_once('=') {
            Some((k, v)) if k.starts_with("--") => (k, Some(v.to_owned())),
            _ => (arg.as_str(), None),
        };
        let spec = specs
            .iter()
            .find(|s| s.name == key || s.aliases.contains(&key))
            .ok_or_else(|| format!("unknown option '{key}'"))?;
        if spec.takes_value {
            let value = match inline {
                Some(v) => v,
                None => iter.next().cloned().ok_or_else(|| format!("option '{key}' requires a value"))?,
            };
            parsed.options.push((spec.name.to_owned(), value));
        } else if inline.is_some() {
            return Err(format!("option '{key}' does not take a value"));
        } else {
            parsed.flags.push(spec.name.to_owned());
        }
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPECS: &[Spec] = &[
        Spec { name: "--namespace", aliases: &["-n"], takes_value: true },
        Spec { name: "--explain", aliases: &[], takes_value: false },
    ];

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parsing() {
        let p = parse(&args(&["-n", "a=b", "--namespace=c=d", "--explain", "expr", "-"]), SPECS).unwrap();
        assert_eq!(p.options, vec![("--namespace".into(), "a=b".into()), ("--namespace".into(), "c=d".into())]);
        assert_eq!(p.flags, vec!["--explain".to_owned()]);
        assert_eq!(p.positionals, vec!["expr".to_owned(), "-".to_owned()]);
        assert!(parse(&args(&["--bogus"]), SPECS).is_err());
        assert!(parse(&args(&["-n"]), SPECS).is_err());
        let p = parse(&args(&["--", "-1"]), SPECS).unwrap();
        assert_eq!(p.positionals, vec!["-1".to_owned()]);
        let p = parse(&args(&["-1 idiv 2", "-(3)", "-$x"]), SPECS).unwrap();
        assert_eq!(p.positionals.len(), 3);
    }
}
