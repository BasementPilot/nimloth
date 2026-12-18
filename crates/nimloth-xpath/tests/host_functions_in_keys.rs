//! Functions of the host that see the focus are no keys for an index (ADR 0029): the index computes
//! keys with another focus.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use nimloth_functions::{FunctionContext, FunctionDefinition, FunctionLibrary, FunctionSignature, parse_sequence_type};
use nimloth_xdm::{AtomicValue, Item, QName, Sequence};
use nimloth_xpath::{DynamicContext, StaticContext, compile};

#[test]
fn keys_that_see_the_focus() {
    let mut library = (*FunctionLibrary::standard()).clone();
    let any = || parse_sequence_type("item()*").unwrap();
    let name = QName::with_prefix(Some("x"), Some("urn:x"), "place");
    let place = |context: &mut dyn FunctionContext, _: &[Sequence]| {
        Ok(Sequence::from(context.context_position().unwrap_or(0) as i64))
    };
    let signature = FunctionSignature::new(name, vec![any()], any());
    library.register(FunctionDefinition::of_host(signature, Arc::new(place)).focus_dependent()).unwrap();
    let mut context = StaticContext::new();
    context.declare_namespace("x", "urn:x").unwrap();
    context.set_functions(Arc::new(library));
    context.declare_variable(QName::local("v"));
    for query in ["for $i in 1 to 8 return $v[x:place(.) = $i]", "for $i in 1 to 8 return $v[x:place(.) eq $i][1]"] {
        let expression = compile(query, &context).unwrap();
        let mut dynamic = DynamicContext::new();
        dynamic
            .set_variable(QName::local("v"), (101..=130).map(|i| Item::Atomic(AtomicValue::from(i as i64))).collect());
        let result = expression.evaluate(&dynamic).unwrap();
        let found: Vec<String> = result.iter().map(|i| i.string_value().unwrap().to_string()).collect();
        assert_eq!(found, (101..=108).map(|i: i64| i.to_string()).collect::<Vec<_>>(), "{query}");
    }
}
