//! Human-readable rendering of compiled expressions (`--explain`).

use std::fmt::Write;

use nimloth_xdm::Item;

use super::ir::{Ir, IrKind, NodeComparison, SetOp};
use crate::ast::NodeTest;

/// Renders the IR as an indented tree.
pub(crate) fn explain(ir: &Ir) -> String {
    let mut out = String::new();
    write_node(ir, 0, &mut out);
    out
}

fn label(ir: &Ir) -> String {
    use IrKind::*;
    match &ir.kind {
        Query(query) => query.label(),
        Const(seq) => {
            let items: Vec<String> = seq
                .iter()
                .map(|i| match i {
                    Item::Atomic(a) => format!("{a:?}"),
                    Item::Node(n) => format!("{n:?}"),
                    other => other.describe(),
                })
                .collect();
            format!("constant ({})", items.join(", "))
        }
        FocusFunctionRef { function, arity } => {
            format!("function reference {}#{arity} (captures focus)", function.name())
        }
        InlineFunction { def, captures } => {
            format!("inline function ({} params, {} captured, {} slots)", def.params.len(), captures.len(), def.slots)
        }
        DynamicCall { args, .. } => {
            let holes = args.iter().filter(|a| a.is_none()).count();
            if holes > 0 { format!("partial application ({holes} placeholders)") } else { "dynamic call".into() }
        }
        MapConstructor(entries) => format!("map constructor ({} entries)", entries.len()),
        ArrayConstructor { square, members } => {
            format!("{} array constructor ({} members)", if *square { "square" } else { "curly" }, members.len())
        }
        Lookup { base, key } => {
            let key = match key {
                super::ir::LookupKey::Name(n) => n.to_string(),
                super::ir::LookupKey::Integer(i) => i.to_string(),
                super::ir::LookupKey::Expr(_) => "(expression)".into(),
                super::ir::LookupKey::Wildcard => "*".into(),
            };
            format!("{}lookup ?{key}", if base.is_none() { "unary " } else { "" })
        }
        LocalVar { slot, name } => format!("variable ${name} (slot {slot})"),
        ExternalVar { index, name } => format!("external variable ${name} (#{index})"),
        ContextItem => "context-item".into(),
        Root => "root".into(),
        Sequence(_) => "sequence".into(),
        Call { function, .. } => format!("call {}", function.signature()),
        Filter { .. } => "filter".into(),
        Hint(_) => "hint for an index".into(),
        Step { axis, test, .. } => {
            let test = match &**test {
                NodeTest::Kind(k) => k.to_string(),
                NodeTest::Name(q) => q.eqname(),
                NodeTest::AnyName => "*".into(),
                NodeTest::Namespace(Some(ns)) => format!("Q{{{ns}}}*"),
                NodeTest::Namespace(None) => "Q{}*".into(),
                NodeTest::LocalName(l) => format!("*:{l}"),
            };
            format!("step {}::{test}", axis.name())
        }
        Path { .. } => "path /".into(),
        SimpleMap { .. } => "simple-map !".into(),
        Or(..) => "or".into(),
        And(..) => "and".into(),
        Compatible(rule, _) => format!("compatible {rule:?}"),
        CompatibleCompare(op, ..) => format!("compatible-comparison {op:?}"),
        GeneralCompare(op, ..) => format!("general-comparison {op:?}"),
        ValueCompare(op, ..) => format!("value-comparison {op:?}"),
        NodeCompare(op, ..) => match op {
            NodeComparison::Is => "node-comparison is".into(),
            NodeComparison::Precedes => "node-comparison <<".into(),
            NodeComparison::Follows => "node-comparison >>".into(),
        },
        Concat(..) => "string-concatenation ||".into(),
        Range(..) => "range to".into(),
        Arithmetic(op, ..) => format!("arithmetic {}", op.symbol()),
        Calculation { slot, links, .. } => format!("calculation of {} operators (slot {slot})", links.len()),
        Set(op, ..) => match op {
            SetOp::Union => "union".into(),
            SetOp::Intersect => "intersect".into(),
            SetOp::Except => "except".into(),
        },
        Unary { negate, .. } => if *negate { "unary -" } else { "unary +" }.into(),
        If { .. } => "if".into(),
        For { slot, .. } => format!("for (slot {slot})"),
        Let { slot, .. } => format!("let (slot {slot})"),
        Quantified { every, slot, .. } => format!("{} (slot {slot})", if *every { "every" } else { "some" }),
        InstanceOf { ty, .. } => format!("instance of {ty}"),
        TreatAs { ty, .. } => format!("treat as {ty}"),
        Cast { target, optional, .. } => {
            format!("cast as {}{}", target.name(), if *optional { "?" } else { "" })
        }
        Castable { target, optional, .. } => {
            format!("castable as {}{}", target.name(), if *optional { "?" } else { "" })
        }
    }
}

fn write_node(ir: &Ir, depth: usize, out: &mut String) {
    let _ = writeln!(out, "{}{}  :: {}", "  ".repeat(depth), label(ir), ir.ty);
    for child in ir.children() {
        write_node(child, depth + 1, out);
    }
    if let IrKind::InlineFunction { def, .. } = &ir.kind {
        write_node(&def.body, depth + 1, out);
    }
}
