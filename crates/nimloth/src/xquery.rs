//! Queries with XQuery 3.1.
//!
//! ```
//! use nimloth::Document;
//! use nimloth::xquery::{Execution, Query};
//!
//! let query = Query::parse(
//!     "declare function local:line($b as element(book)) as element(line) {
//!        <line>{$b/title || ': ' || $b/@price}</line>
//!      };
//!      for $b in /books/book
//!      order by xs:decimal($b/@price)
//!      return local:line($b)",
//! )?;
//! let books = Document::parse(
//!     "<books><book price='30'><title>B</title></book><book price='9'><title>A</title></book></books>",
//! )?;
//! let result = Execution::new(&query).source(books.root()).run()?;
//! assert_eq!(result.serialize()?, "<line>A: 9</line><line>B: 30</line>");
//! # Ok::<(), nimloth::Error>(())
//! ```

pub use nimloth_xquery::{Execution, ModuleFunction, Outcome, Query, QueryBuilder, decode};
