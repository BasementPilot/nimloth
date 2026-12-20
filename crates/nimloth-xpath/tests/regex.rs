//! Regular expression functions and Unicode normalization (F&O 3.1 §5.4.6,
//! §5.6).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
use common::{assert_error, assert_eval};

#[test]
fn matches() {
    assert_eval("matches('abracadabra', 'bra')", "true");
    assert_eval("matches('abracadabra', '^a.*a$')", "true");
    assert_eval("matches('abracadabra', '^bra')", "false");
    assert_eval("matches((), 'a')", "false");
    assert_eval(r"matches('Mad Hatter', '^\p{Lu}\p{Ll}+\s\p{Lu}')", "true");
    assert_eval("matches('Kelvin', 'KELVIN', 'i')", "true");
    assert_eval("matches('q', '[^Q]', 'i')", "false");
    assert_eval(r"matches('m', '\p{Lu}', 'i')", "false");
    assert_eval("matches('a.b', '.', 'q')", "true");
    assert_eval("matches('axb', 'a.b', 'q')", "false");
    assert_eval("matches('ab', 'a b', 'x')", "true");
    assert_eval("matches('line1&#10;line2', '^line2$', 'm')", "false");
    assert_eval("matches(concat('a', codepoints-to-string(10), 'b'), '^b$', 'm')", "true");
    assert_eval("matches('aaa', 'a{2147483647}')", "false");
    assert_eval("matches('aaaa', '^(a?){3,40}$')", "true");
    assert_eval("matches(string-join((1 to 100) ! 'a'), '^a{50,100}$')", "true");
    assert_eval("matches(string-join((1 to 101) ! 'a'), '^a{50,100}$')", "false");
    assert_eval(r"matches('abcabc', '^(abc)\1$')", "true");
    assert_eval("matches('bcd', '^[a-z-[aeiou]]+$')", "true");
}

/// Expressions of single characters have a way of their own.
#[test]
fn plain_characters() {
    assert_eval("string-join(tokenize('a, b,c, ', ', '), '|')", "a|b,c|");
    assert_eval("string-join(tokenize(' ä ö', ' '), '|')", "|ä|ö");
    assert_eval("count(tokenize('', ' '))", "0");
    assert_eval("replace('aé1é2', 'é[0-9]', '<$0$1>')", "a<é1><é2>");
    assert_eval("replace('aaa', 'aa', 'b')", "ba");
    assert_eval("replace('a.b', '.', '$', 'q')", "a$b");
    assert_eval("replace('Ab', 'a', 'x', 'i')", "xb");
    assert_eval("matches('xyz', 'yz') and not(matches('xyz', 'zy')) and not(matches('', 'a'))", "true");
    assert_error("replace('a', 'a', '$')", "FORX0004");
}

#[test]
fn matches_errors() {
    assert_error("matches('a', '(')", "FORX0002");
    assert_error("matches('a', 'a**')", "FORX0002");
    assert_error(r"matches('a', '\p{IsNoSuchBlock}')", "FORX0002");
    assert_error(r"matches('a', '(a)\2')", "FORX0002");
    assert_error("matches('a', 'a', 'k')", "FORX0001");
}

#[test]
fn replace() {
    assert_eval("replace('abracadabra', 'bra', '*')", "a*cada*");
    assert_eval("replace('abracadabra', 'a.*a', '*')", "*");
    assert_eval("replace('abracadabra', 'a.*?a', '*')", "*c*bra");
    assert_eval("replace('abracadabra', 'a(.)', 'a$1$1')", "abbraccaddabbra");
    assert_eval("replace('darted', '^(.*?)d(.*)$', '$1c$2')", "carted");
    assert_eval(r"replace('abc', '(b)', '\$$1\\')", r"a$b\c");
    assert_eval("replace('abc', 'b', '$0$0')", "abbc");
    assert_eval("replace('abc', '(b)', '$12')", "ab2c");
    assert_eval("replace('a.b', '.', '$', 'q')", "a$b");
    assert_eval("replace((), 'a', 'b')", "");
    assert_error("replace('abc', '.?', 'x')", "FORX0003");
    assert_error("replace('abc', 'b', '$')", "FORX0004");
    assert_error(r"replace('abc', 'b', '\n')", "FORX0004");
}

#[test]
fn tokenize() {
    assert_eval("string-join(tokenize(' red green  blue '), '|')", "red|green|blue");
    assert_eval(r"string-join(tokenize('The cat sat', '\s+'), '|')", "The|cat|sat");
    assert_eval(r"string-join(tokenize('1, 15, 24, 50', ',\s*'), '|')", "1|15|24|50");
    assert_eval("count(tokenize(',a,', ','))", "3");
    assert_eval("count(tokenize('', ','))", "0");
    assert_error("tokenize('abc', 'x*')", "FORX0003");
}

#[test]
fn analyze_string() {
    assert_eval(
        r"string-join(analyze-string('The cat sat', '\w+')/* ! local-name(), ' ')",
        "match non-match match non-match match",
    );
    assert_eval(r"analyze-string('2024-01', '(\d+)-(\d+)')//*:group[@nr = 2] ! string()", "01");
    assert_eval("count(analyze-string('abc', '((a)(b))c')//*:group)", "3");
    assert_eval("analyze-string('abc', '((a)(b))c')/*:match/*:group/*:group[2]/@nr/string()", "3");
    assert_eval("namespace-uri(analyze-string('a', 'a'))", "http://www.w3.org/2005/xpath-functions");
    assert_eval("string(analyze-string('xay', 'a'))", "xay");
    assert_error("analyze-string('a', '')", "FORX0003");
}

#[test]
fn normalize_unicode() {
    assert_eval("string-to-codepoints(normalize-unicode(codepoints-to-string((101, 769))))", "233");
    assert_eval("string-to-codepoints(normalize-unicode(codepoints-to-string(233), 'NFD'))", "101 769");
    assert_eval("normalize-unicode(codepoints-to-string(64257), 'nfkc')", "fi");
    assert_eval("normalize-unicode(codepoints-to-string(64257), '')", "\u{FB01}");
    assert_error("normalize-unicode('a', 'NFX')", "FOCH0003");
    assert_eval("string-to-codepoints(normalize-unicode(codepoints-to-string(2494), ' fully-normalized '))", "32 2494");
    assert_eval("string-to-codepoints(normalize-unicode(codepoints-to-string((101, 769)), 'FULLY-NORMALIZED'))", "233");
    assert_eval("normalize-unicode((), 'FULLY-NORMALIZED')", "");
}

#[test]
fn deep_inputs_do_not_overflow() {
    // The matcher uses an explicit stack.
    assert_eval("matches(string-join((1 to 200000) ! 'ab'), '^(ab)*$')", "true");
    assert_eval("matches(string-join((1 to 100000) ! 'a'), '^(a|b)*?$')", "true");
}
