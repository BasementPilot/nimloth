//! Every error code of the specifications is raised somewhere and has a test in
//! this repository, or a reason why it is never raised. The suites are
//! not needed for that.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The codes in XQuery 3.1 (with XPath 3.1), F&O 3.1, Serialization 3.1 and XSLT 3.0,
/// by what they start with.
const CODES: &[(&str, &str)] = &[
    ("FOAP", "0001"),
    ("FOAR", "0001 0002"),
    ("FOAY", "0001 0002"),
    ("FOCA", "0001 0002 0003 0005 0006"),
    ("FOCH", "0001 0002 0003 0004"),
    ("FODC", "0001 0002 0003 0004 0005 0006 0010"),
    ("FODF", "1280 1310"),
    ("FODT", "0001 0002 0003"),
    ("FOER", "0000 0001"),
    ("FOFD", "1340 1350"),
    ("FOJS", "0001 0003 0004 0005 0006 0007"),
    ("FONS", "0004 0005"),
    ("FOQM", "0001 0002 0003 0005 0006"),
    ("FORG", "0001 0002 0003 0004 0005 0006 0008 0009 0010"),
    ("FORX", "0001 0002 0003 0004"),
    ("FOTY", "0012 0013 0014 0015"),
    ("FOUT", "1170 1190 1200"),
    ("FOXT", "0001 0002 0003 0004 0006"),
    ("SENR", "0001"),
    ("SEPM", "0004 0009 0010 0016 0017 0018 0019"),
    ("SERE", "0003 0005 0006 0008 0012 0014 0015 0020 0021 0022 0023"),
    ("SESU", "0007 0011 0013"),
    ("XPDY", "0002 0050 0130"),
    ("XPST", "0001 0003 0005 0008 0017 0051 0080 0081"),
    ("XPTY", "0004 0018 0019 0020 0117"),
    ("XQDY", "0025 0026 0027 0041 0044 0054 0061 0064 0072 0074 0084 0091 0092 0096 0101 0102 0136 0137"),
    (
        "XQST",
        "0009 0012 0013 0016 0022 0031 0032 0033 0034 0035 0038 0039 0040 0045 0046 0047 0048 0049 0052 0055 0057 0058 0059 0060 0065 0066 0067 0068 0069 0070 0071 0075 0076 0079 0085 0087 0088 0089 0090 0094 0097 0098 0099 0103 0104 0106 0108 0109 0110 0111 0113 0114 0115 0116 0118 0119 0125 0129 0134",
    ),
    ("XQTY", "0024 0030 0086 0105"),
    (
        "XTDE",
        "0030 0040 0041 0044 0045 0050 0160 0290 0410 0420 0430 0440 0450 0540 0555 0560 0640 0700 0820 0830 0835 0850 0855 0860 0865 0890 0905 0920 0925 0930 0980 1030 1035 1061 1071 1110 1140 1145 1160 1162 1260 1270 1360 1370 1380 1390 1400 1420 1425 1428 1440 1450 1460 1480 1490 1500 1665 2210 2220 3052 3160 3175 3240 3245 3250 3260 3340 3350 3362 3365 3400 3480 3490 3510 3530",
    ),
    ("XTMM", "9000 9001"),
    (
        "XTSE",
        "0010 0020 0080 0085 0090 0110 0120 0125 0130 0150 0165 0170 0180 0190 0210 0215 0220 0260 0265 0270 0280 0340 0350 0370 0500 0530 0545 0550 0580 0620 0630 0650 0660 0670 0680 0690 0710 0730 0740 0760 0770 0805 0808 0809 0810 0812 0840 0870 0880 0910 0940 0975 1015 1017 1040 1060 1070 1080 1090 1130 1205 1210 1220 1222 1290 1295 1300 1430 1505 1520 1530 1560 1570 1580 1590 1600 1650 1660 2200 3000 3005 3008 3010 3020 3022 3025 3030 3032 3040 3050 3051 3055 3058 3060 3070 3075 3080 3085 3087 3088 3089 3105 3120 3125 3130 3140 3150 3155 3185 3190 3195 3200 3280 3300 3350 3430 3440 3450 3460 3470 3500 3520 3540",
    ),
    (
        "XTTE",
        "0505 0510 0570 0590 0780 0945 0950 0990 1000 1020 1100 1510 1512 1515 1535 1540 1545 1550 1555 2230 3090 3100 3110 3165 3170 3180 3210 3360 3375",
    ),
];

/// Codes that are never raised, and why.
const NOT_RAISED: &[(&str, &str)] = &[
    ("FOCH0004", "every collation has collation units and keys"),
    ("FODC0003", "a resource is read once, so that the result stays the same"),
    ("FODC0010", "there is serialization"),
    ("FOER0001", "an example in XQuery 3.1 §3.20; no function raises it"),
    ("FORG0009", "fn:resolve-uri has no other reason to fail than those of FORG0002"),
    ("FOXT0006", "characters of XML 1.1 are accepted in documents and strings of every version"),
    ("SERE0003", "what the data model allows can always be written, or another code says why not"),
    ("SERE0005", "the same names are allowed in XML 1.0 (fifth edition) and XML 1.1"),
    ("XPST0001", "every component of the static context has a value or a code of its own"),
    ("XPST0005", "optional without the Static Typing Feature (XPath 3.1 §2.3.1)"),
    ("XQDY0136", "only named in the list of changes; replaced by XPTY0004"),
    ("XQST0009", "for processors without the Schema Aware Feature"),
    ("XQST0013", "there are no pragmas that are known"),
    ("XQST0016", "for processors without the Module Feature"),
    ("XQST0046", "optional; such a URI cannot be found later"),
    ("XQST0129", "for processors without the Higher-Order Function Feature"),
    ("XTDE0160", "there is backwards-compatible behaviour for every version"),
    ("XTDE1420", "functions of the host raise the errors that the host chooses"),
    ("XTDE1665", "for processors without an optional feature"),
    ("XTDE3240", "replaced by FOJS0001 with XPath 3.1 (XSLT 3.0 §22)"),
    ("XTDE3245", "replaced by FOJS0004 with XPath 3.1"),
    ("XTDE3250", "replaced by FOJS0007 with XPath 3.1"),
    ("XTDE3260", "replaced by FOJS0005 with XPath 3.1"),
    ("XTSE1650", "for processors that are not schema-aware"),
    ("XTSE1660", "for processors that are not schema-aware"),
    ("XTSE3430", "optional for processors without the streaming feature (XSLT 3.0 §19)"),
    ("XTSE3540", "for processors without higher-order functions"),
];

/// Codes that are there for limits of other types, which cannot be reached.
const NOT_TESTED: &[(&str, &str)] = &[
    ("FOCA0001", "every finite number and integer fits into xs:decimal"),
    ("XQST0075", "pegnix-xquery always has validation; only pegnix-xpath alone does not"),
];

fn rust_files(directory: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, found);
        } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("error_codes_listed.rs") {
            found.push(path);
        }
    }
}

/// The codes in string literals of `text`, without comments.
fn codes(text: &str) -> BTreeSet<String> {
    let lines = text.lines().filter(|l| !l.trim_start().starts_with("//"));
    let words = lines.flat_map(|l| l.split(|c: char| !c.is_ascii_alphanumeric()));
    let is_code = |w: &&str| {
        w.len() == 8 && w[..4].bytes().all(|b| b.is_ascii_uppercase()) && w[4..].bytes().all(|b| b.is_ascii_digit())
    };
    words.filter(is_code).map(str::to_owned).collect()
}

#[test]
fn every_code_is_raised_and_tested() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
    if !root.join("crates").is_dir() {
        return; // The tests run without the sources, such as in WebAssembly.
    }
    let mut files = Vec::new();
    rust_files(&root.join("crates"), &mut files);
    rust_files(&root.join("tests").join("integration").join("tests"), &mut files);
    let (mut raised, mut tested) = (BTreeSet::new(), BTreeSet::new());
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        if file.components().any(|c| c.as_os_str() == "tests") {
            tested.extend(codes(&text));
        } else {
            let (source, tests) = text.split_once("#[cfg(test)]").unwrap_or((&text, ""));
            raised.extend(codes(source));
            tested.extend(codes(tests));
        }
    }
    let reasons: BTreeMap<&str, &str> = NOT_RAISED.iter().copied().collect();
    let mut wrong = Vec::new();
    for code in CODES.iter().flat_map(|(start, ends)| ends.split(' ').map(move |end| format!("{start}{end}"))) {
        match (reasons.contains_key(&*code), raised.contains(&code), tested.contains(&code)) {
            (true, true, _) => wrong.push(format!("{code} is raised, so it needs no reason")),
            (false, false, _) => wrong.push(format!("{code} is not raised")),
            (false, true, false) if NOT_TESTED.iter().all(|(c, _)| *c != code) => {
                wrong.push(format!("{code} has no test"))
            }
            _ => {}
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
