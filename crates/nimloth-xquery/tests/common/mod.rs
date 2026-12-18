//! Helpers for the tests of queries.

#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use nimloth_xdm::Error;
use nimloth_xml::{OutputParams, ParseOptions, parse_str};
use nimloth_xquery::{Execution, Query, QueryBuilder};

/// Runs a query without a context item and serializes the result, with items
/// of sequences separated by spaces.
pub fn run(query: &str) -> Result<String, Error> {
    run_with(Query::builder(), query)
}

pub fn run_with(builder: QueryBuilder, query: &str) -> Result<String, Error> {
    let query = builder.compile(query)?;
    Execution::new(&query).run()?.serialize()
}

#[track_caller]
pub fn gives(query: &str, expected: &str) {
    match run(query) {
        Ok(found) => assert_eq!(found, expected, "{query}"),
        Err(e) => panic!("{query}: {e}"),
    }
}

/// The result for a context document.
#[track_caller]
pub fn gives_for(document: &str, query: &str, expected: &str) {
    let source = parse_str(document, &ParseOptions::default()).unwrap().root();
    let query = Query::parse(query).unwrap();
    match Execution::new(&query).source(source).run().and_then(|r| r.serialize()) {
        Ok(found) => assert_eq!(found, expected),
        Err(e) => panic!("{e}"),
    }
}

/// The error is found before the query runs.
#[track_caller]
pub fn refused(query: &str, code: &str) {
    match Query::parse(query) {
        Ok(_) => panic!("{query}: no error instead of {code}"),
        Err(e) => assert!(e.is(code), "{query}: {e} instead of {code}"),
    }
}

/// The error is found when the query runs.
#[track_caller]
pub fn fails(query: &str, code: &str) {
    match Query::parse(query) {
        Err(e) => panic!("{query}: {e} already when compiling"),
        Ok(query) => match Execution::new(&query).run() {
            Ok(result) => panic!("{:?} instead of {code}", result.serialize()),
            Err(e) => assert!(e.is(code), "{e} instead of {code}"),
        },
    }
}

/// Parameters that only omit the XML declaration.
pub fn plain() -> OutputParams {
    OutputParams::default()
}
