//! Trigonometric and exponential functions (F&O 3.1 §4.8), computed with
//! IEEE 754 double arithmetic.

use nimloth_xdm::{AtomicValue, Result, Sequence};

use super::Registrar;
use super::util::{double_arg, opt_atomic};

pub(super) fn register(r: &mut Registrar<'_>) {
    r.add("math:pi", &[], "xs:double", |_, _| Ok(Sequence::from(std::f64::consts::PI)));
    r.add("math:exp", &["xs:double?"], "xs:double?", |_, a| unary(a, f64::exp));
    r.add("math:exp10", &["xs:double?"], "xs:double?", |_, a| unary(a, |x| 10f64.powf(x)));
    r.add("math:log", &["xs:double?"], "xs:double?", |_, a| unary(a, f64::ln));
    r.add("math:log10", &["xs:double?"], "xs:double?", |_, a| unary(a, f64::log10));
    r.add("math:sqrt", &["xs:double?"], "xs:double?", |_, a| unary(a, f64::sqrt));
    r.add("math:sin", &["xs:double?"], "xs:double?", |_, a| unary(a, f64::sin));
    r.add("math:cos", &["xs:double?"], "xs:double?", |_, a| unary(a, f64::cos));
    r.add("math:tan", &["xs:double?"], "xs:double?", |_, a| unary(a, f64::tan));
    r.add("math:asin", &["xs:double?"], "xs:double?", |_, a| unary(a, f64::asin));
    r.add("math:acos", &["xs:double?"], "xs:double?", |_, a| unary(a, f64::acos));
    r.add("math:atan", &["xs:double?"], "xs:double?", |_, a| unary(a, f64::atan));
    r.add("math:atan2", &["xs:double", "xs:double"], "xs:double", |_, a| {
        Ok(Sequence::from(double_arg(&a[0]).atan2(double_arg(&a[1]))))
    });
    r.add("math:pow", &["xs:double?", "xs:numeric"], "xs:double?", |_, a| {
        if opt_atomic(&a[0]).is_none() {
            return Ok(Sequence::empty());
        }
        let x = double_arg(&a[0]);
        let y = double_arg(&a[1]);
        // F&O §4.8.10: pow(-1, ±INF) is 1, as in IEEE 754-2008.
        let result = if x == -1.0 && y.is_infinite() { 1.0 } else { x.powf(y) };
        Ok(Sequence::from(AtomicValue::Double(result)))
    });
}

fn unary(args: &[Sequence], f: impl Fn(f64) -> f64) -> Result<Sequence> {
    match opt_atomic(&args[0]) {
        Some(_) => Ok(Sequence::from(f(double_arg(&args[0])))),
        None => Ok(Sequence::empty()),
    }
}
