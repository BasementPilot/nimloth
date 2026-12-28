//! URI reference resolution (RFC 3986 §5.2), used for base URIs
//! (`xml:base`, `fn:base-uri`, `fn:resolve-uri`).

/// The five components of a URI reference.
struct Parts<'a> {
    scheme: Option<&'a str>,
    authority: Option<&'a str>,
    path: &'a str,
    query: Option<&'a str>,
    fragment: Option<&'a str>,
}

/// Splits a reference following RFC 3986 Appendix B.
fn split(uri: &str) -> Parts<'_> {
    let (rest, fragment) = match uri.split_once('#') {
        Some((r, f)) => (r, Some(f)),
        None => (uri, None),
    };
    let (rest, query) = match rest.split_once('?') {
        Some((r, q)) => (r, Some(q)),
        None => (rest, None),
    };
    let scheme_end = rest.find(':').filter(|&i| {
        i > 0
            && rest[..i].starts_with(|c: char| c.is_ascii_alphabetic())
            && rest[..i].chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
            && !rest[..i].contains('/')
    });
    let (scheme, rest) = match scheme_end {
        Some(i) => (Some(&rest[..i]), &rest[i + 1..]),
        None => (None, rest),
    };
    let (authority, path) = match rest.strip_prefix("//") {
        Some(after) => {
            let end = after.find('/').unwrap_or(after.len());
            (Some(&after[..end]), &after[end..])
        }
        None => (None, rest),
    };
    Parts { scheme, authority, path, query, fragment }
}

/// Whether `s` is syntactically a valid URI (or IRI) reference: no
/// characters excluded by RFC 3986/3987, well-formed percent-encodings, and
/// no colon in the first segment of a relative path.
pub fn is_valid_reference(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                let hex = |j: usize| bytes.get(j).is_some_and(u8::is_ascii_hexdigit);
                if !hex(i + 1) || !hex(i + 2) {
                    return false;
                }
                i += 3;
                continue;
            }
            b' ' | b'"' | b'<' | b'>' | b'\\' | b'^' | b'`' | b'{' | b'|' | b'}' => return false,
            b if b < 0x20 || b == 0x7F => return false,
            _ => {}
        }
        i += 1;
    }
    let parts = split(s);
    if s.matches('#').count() > 1 {
        return false;
    }
    if parts.scheme.is_none() && parts.authority.is_none() {
        let first = parts.path.split('/').next().unwrap_or("");
        if first.contains(':') {
            return false;
        }
    }
    true
}

/// Whether `uri` has a scheme (is absolute or has a fragment only after one).
pub fn is_absolute(uri: &str) -> bool {
    split(uri).scheme.is_some()
}

/// RFC 3986 §5.2.4. The result has the segments that are left, with the slash before each of them.
fn remove_dot_segments(path: &str) -> String {
    let mut output: Vec<(&str, &str)> = Vec::new();
    // The first segment of a relative path has no slash, and neither has what follows dots at its start.
    let mut slash = "";
    let rest = path.strip_prefix('/').inspect(|_| slash = "/").unwrap_or(path);
    let mut segments = rest.split('/').peekable();
    while let Some(segment) = segments.next() {
        match segment {
            "." | ".." if slash.is_empty() => {}
            "." | ".." => {
                if segment == ".." {
                    output.pop();
                }
                if segments.peek().is_none() {
                    output.push(("/", ""));
                }
            }
            s => {
                output.push((slash, s));
                slash = "/";
            }
        }
    }
    output.into_iter().flat_map(|(slash, segment)| [slash, segment]).collect()
}

/// RFC 3986 §5.2.3.
fn merge(base: &Parts<'_>, reference_path: &str) -> String {
    if base.authority.is_some() && base.path.is_empty() {
        format!("/{reference_path}")
    } else {
        match base.path.rfind('/') {
            Some(i) => format!("{}{reference_path}", &base.path[..=i]),
            None => reference_path.to_owned(),
        }
    }
}

/// Resolves `reference` against the absolute URI `base` (RFC 3986 §5.2.2).
/// Returns `None` if `base` is not absolute.
pub fn resolve(base: &str, reference: &str) -> Option<String> {
    let r = split(reference);
    let b = split(base);
    b.scheme?;
    let (scheme, authority, path, query);
    if r.scheme.is_some() {
        scheme = r.scheme;
        authority = r.authority;
        path = remove_dot_segments(r.path);
        query = r.query;
    } else {
        scheme = b.scheme;
        if r.authority.is_some() {
            authority = r.authority;
            path = remove_dot_segments(r.path);
            query = r.query;
        } else {
            authority = b.authority;
            if r.path.is_empty() {
                path = b.path.to_owned();
                query = r.query.or(b.query);
            } else {
                path = if r.path.starts_with('/') {
                    remove_dot_segments(r.path)
                } else {
                    remove_dot_segments(&merge(&b, r.path))
                };
                query = r.query;
            }
        }
    }
    let mut out = String::new();
    if let Some(s) = scheme {
        out.push_str(s);
        out.push(':');
    }
    if let Some(a) = authority {
        out.push_str("//");
        out.push_str(a);
    }
    if authority.is_none() && path.starts_with("//") {
        // Otherwise the first segment would be read as an authority.
        out.push_str("/.");
    }
    out.push_str(&path);
    if let Some(q) = query {
        out.push('?');
        out.push_str(q);
    }
    if let Some(f) = r.fragment {
        out.push('#');
        out.push_str(f);
    }
    Some(out)
}

/// Converts an absolute file-system path to a `file:` URI, percent-encoding
/// characters that are not allowed in a URI path.
///
/// The URI has no `.` and `..`, so that it is the same as that of a reference to the file from
/// another document (RFC 3986 §5.2.4). Windows removes them from absolute paths, other systems do not.
pub fn file_path_to_uri(path: &str) -> String {
    // Elsewhere, a file can have `\` in its name.
    let is_windows = cfg!(windows)
        || path.starts_with("\\\\")
        || matches!(path.as_bytes(), [d, b':', b'/' | b'\\', ..] if d.is_ascii_alphabetic());
    let normalized = if is_windows { path.replace('\\', "/") } else { path.to_owned() };
    let normalized = normalized.strip_prefix("//?/").unwrap_or(&normalized);
    let mut out = String::from("file://");
    if !normalized.starts_with('/') {
        out.push('/');
    }
    // `..` cannot lead out of a drive.
    let (drive, rest) = match normalized.as_bytes() {
        [d, b':', b'/', ..] if d.is_ascii_alphabetic() => normalized.split_at(2),
        _ => ("", normalized),
    };
    let dotted = rest.split('/').any(|segment| matches!(segment, "." | ".."));
    let path = if dotted { remove_dot_segments(rest) } else { rest.to_owned() };
    encode_path(&mut out, drive);
    encode_path(&mut out, &path);
    out
}

/// Adds a part of the path of a file to the URI of what is before it.
pub fn encode_path(uri: &mut String, path: &str) {
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~:!$&'()*+,;=@".contains(&b) {
            uri.push(char::from(b));
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
}

/// The file-system path of a `file:` URI (percent-decoded). Only local
/// absolute paths are accepted: a host name, or a path that Windows would
/// take for a network share or device (`//server/share`), would turn a
/// file access into a network access.
pub fn file_uri_to_path(uri: &str) -> Option<String> {
    let path = decode_file_path(uri)?;
    let separator = |b: &u8| matches!(b, b'/' | b'\\');
    let bytes = path.as_bytes();
    if bytes.contains(&0) || (bytes.first().is_some_and(separator) && bytes.get(1).is_some_and(separator)) {
        return None;
    }
    Some(path)
}

/// What follows the scheme of a `file:` URI. Schemes can have capital letters (RFC 3986 §3.1).
pub fn after_file_scheme(uri: &str) -> Option<&str> {
    uri.split_at_checked(5).filter(|(scheme, _)| scheme.eq_ignore_ascii_case("file:")).map(|(_, rest)| rest)
}

fn decode_file_path(uri: &str) -> Option<String> {
    let rest = after_file_scheme(uri)?;
    let rest = match rest.strip_prefix("//") {
        Some(rest) => rest.strip_prefix("localhost").filter(|r| r.starts_with('/')).unwrap_or(rest),
        None => rest,
    };
    if !rest.starts_with('/') {
        return None;
    }
    let mut path = percent_decode(rest)?;
    // `file:///C:/x` → `C:/x` on Windows, also with `%3A`; keep the leading slash elsewhere.
    if matches!(path.as_bytes(), [b'/', d, b':', ..] if d.is_ascii_alphabetic()) {
        path.remove(0);
    }
    Some(path)
}

/// Replaces `%hh` by the bytes it stands for, or `None` if that is not UTF-8
/// or a percent sign stands alone.
pub fn percent_decode(text: &str) -> Option<String> {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let mut digit = || char::from(bytes.next()?).to_digit(16);
            let (high, low) = (digit()?, digit()?);
            out.push(u8::try_from(high * 16 + low).ok()?);
        } else {
            out.push(byte);
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "http://a/b/c/d;p?q";

    #[test]
    fn percent_decoding() {
        assert_eq!(percent_decode("a%C3%a9%25").as_deref(), Some("aé%"));
        for wrong in ["%", "%4", "%+1", "%g0", "%ff"] {
            assert_eq!(percent_decode(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn rfc3986_normal_examples() {
        for (r, expected) in [
            ("g:h", "g:h"),
            ("g", "http://a/b/c/g"),
            ("./g", "http://a/b/c/g"),
            ("g/", "http://a/b/c/g/"),
            ("/g", "http://a/g"),
            ("//g", "http://g"),
            ("?y", "http://a/b/c/d;p?y"),
            ("g?y", "http://a/b/c/g?y"),
            ("#s", "http://a/b/c/d;p?q#s"),
            ("g#s", "http://a/b/c/g#s"),
            ("", "http://a/b/c/d;p?q"),
            (".", "http://a/b/c/"),
            ("./", "http://a/b/c/"),
            ("..", "http://a/b/"),
            ("../", "http://a/b/"),
            ("../g", "http://a/b/g"),
            ("../..", "http://a/"),
            ("../../g", "http://a/g"),
            ("../../../g", "http://a/g"),
            ("/./g", "http://a/g"),
            ("g.", "http://a/b/c/g."),
            ("./../g", "http://a/b/g"),
            ("g/../h", "http://a/b/c/h"),
        ] {
            assert_eq!(resolve(BASE, r).as_deref(), Some(expected), "{r}");
        }
        assert_eq!(resolve("relative/x", "y"), None);
    }

    #[test]
    fn files() {
        assert_eq!(file_path_to_uri("D:\\a b\\c.xml"), "file:///D:/a%20b/c.xml");
        assert_eq!(file_path_to_uri("/tmp/x.xml"), "file:///tmp/x.xml");
        assert_eq!(file_path_to_uri("/a/tests/../b/./x..y/.z"), "file:///a/b/x..y/.z");
        assert_eq!(file_path_to_uri("/../../x"), "file:///x");
        assert_eq!(file_path_to_uri("/a/.."), "file:///");
        let expected = if cfg!(windows) { "file:///a/b" } else { "file:///a%5Cb" };
        assert_eq!(file_path_to_uri("/a\\b"), expected);
        assert_eq!(file_uri_to_path("file:///a%5Cb").as_deref(), Some("/a\\b"));
        assert_eq!(file_path_to_uri("\\\\?\\D:\\..\\a\\..\\x.xml"), "file:///D:/x.xml");
        assert!(is_absolute("file:///x"));
        assert!(!is_absolute("a/b"));
    }

    #[test]
    fn file_paths() {
        assert_eq!(file_uri_to_path("file:///C:/a%20b/c.txt").as_deref(), Some("C:/a b/c.txt"));
        assert_eq!(file_uri_to_path("file:///C%3A/x").as_deref(), Some("C:/x"));
        assert_eq!(file_uri_to_path("file:///%43:/x").as_deref(), Some("C:/x"));
        assert_eq!(file_uri_to_path("file:///CC:/x").as_deref(), Some("/CC:/x"));
        assert_eq!(file_uri_to_path("file:///tmp/x").as_deref(), Some("/tmp/x"));
        assert_eq!(file_uri_to_path("file:/tmp/x").as_deref(), Some("/tmp/x"));
        assert_eq!(file_uri_to_path("FILE:///tmp/X").as_deref(), Some("/tmp/X"));
        assert_eq!(file_uri_to_path("File:/C:/x").as_deref(), Some("C:/x"));
        assert_eq!(file_uri_to_path("fil\u{e9}:/x"), None);
        assert_eq!(file_uri_to_path("file://localhost/tmp/x").as_deref(), Some("/tmp/x"));
        for rejected in [
            "http://x/y",
            "file://server/share/x",
            "file:////server/share/x",
            "file:///%5Cserver%5Cshare",
            "file:///%2Fserver/share",
            "file:relative",
            "file:///tmp/x%00.txt",
        ] {
            assert_eq!(file_uri_to_path(rejected), None, "{rejected}");
        }
    }
}
