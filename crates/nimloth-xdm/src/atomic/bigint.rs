//! Arbitrary-precision signed integers (sign and magnitude, base 2^32).
//!
//! Used behind [`super::Integer`] and [`super::Decimal`] when values do not
//! fit in `i128`. Algorithms: schoolbook addition, subtraction and
//! multiplication; Knuth's Algorithm D for division (TAOCP vol. 2, §4.3.1).

use std::cmp::Ordering;
use std::fmt;

/// A signed arbitrary-precision integer. Invariants: `mag` has no trailing
/// (most significant) zero limbs, and zero is never negative.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct BigInt {
    negative: bool,
    mag: Vec<u32>,
}

fn trim(mut v: Vec<u32>) -> Vec<u32> {
    while v.last() == Some(&0) {
        v.pop();
    }
    v
}

fn cmp_mag(a: &[u32], b: &[u32]) -> Ordering {
    a.len().cmp(&b.len()).then_with(|| a.iter().rev().cmp(b.iter().rev()))
}

fn add_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
    let (long, short) = if a.len() >= b.len() { (a, b) } else { (b, a) };
    let mut out = Vec::with_capacity(long.len() + 1);
    let mut carry = 0u64;
    for (i, &x) in long.iter().enumerate() {
        let s = u64::from(x) + u64::from(short.get(i).copied().unwrap_or(0)) + carry;
        out.push(s as u32);
        carry = s >> 32;
    }
    if carry > 0 {
        out.push(carry as u32);
    }
    out
}

/// `a - b` for `a >= b`.
fn sub_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(a.len());
    let mut borrow = 0i64;
    for (i, &x) in a.iter().enumerate() {
        let mut d = i64::from(x) - i64::from(b.get(i).copied().unwrap_or(0)) - borrow;
        borrow = if d < 0 {
            d += 1 << 32;
            1
        } else {
            0
        };
        out.push(d as u32);
    }
    trim(out)
}

fn mul_mag(a: &[u32], b: &[u32]) -> Vec<u32> {
    if a.is_empty() || b.is_empty() {
        return Vec::new();
    }
    let mut out = vec![0u32; a.len() + b.len()];
    for (i, &x) in a.iter().enumerate() {
        let mut carry = 0u64;
        for (j, &y) in b.iter().enumerate() {
            let t = u64::from(x) * u64::from(y) + u64::from(out[i + j]) + carry;
            out[i + j] = t as u32;
            carry = t >> 32;
        }
        let mut k = i + b.len();
        while carry > 0 {
            let t = u64::from(out[k]) + carry;
            out[k] = t as u32;
            carry = t >> 32;
            k += 1;
        }
    }
    trim(out)
}

fn divrem_small(a: &[u32], d: u32) -> (Vec<u32>, u32) {
    let mut q = vec![0u32; a.len()];
    let mut rem = 0u64;
    for i in (0..a.len()).rev() {
        let cur = (rem << 32) | u64::from(a[i]);
        q[i] = (cur / u64::from(d)) as u32;
        rem = cur % u64::from(d);
    }
    (trim(q), rem as u32)
}

fn shl_bits(a: &[u32], s: u32) -> Vec<u32> {
    if s == 0 {
        return a.to_vec();
    }
    let mut out = Vec::with_capacity(a.len() + 1);
    let mut carry = 0u32;
    for &x in a {
        out.push((x << s) | carry);
        carry = x >> (32 - s);
    }
    out.push(carry);
    out
}

fn shr_bits(a: &[u32], s: u32) -> Vec<u32> {
    if s == 0 {
        return trim(a.to_vec());
    }
    let mut out = vec![0u32; a.len()];
    for i in 0..a.len() {
        let hi = a.get(i + 1).copied().unwrap_or(0);
        out[i] = (a[i] >> s) | (hi << (32 - s));
    }
    trim(out)
}

/// Knuth's Algorithm D: quotient and remainder of magnitudes, `v` non-empty.
fn divrem_mag(u: &[u32], v: &[u32]) -> (Vec<u32>, Vec<u32>) {
    if cmp_mag(u, v) == Ordering::Less {
        return (Vec::new(), u.to_vec());
    }
    if v.len() == 1 {
        let (q, r) = divrem_small(u, v[0]);
        return (q, trim(vec![r]));
    }
    let s = v[v.len() - 1].leading_zeros();
    let vn = trim(shl_bits(v, s));
    let mut un = shl_bits(u, s);
    if un.len() == u.len() {
        un.push(0);
    }
    let n = vn.len();
    let m = un.len() - n - 1;
    let mut q = vec![0u32; m + 1];
    let base: u64 = 1 << 32;
    for j in (0..=m).rev() {
        let num = (u64::from(un[j + n]) << 32) | u64::from(un[j + n - 1]);
        let mut qhat = num / u64::from(vn[n - 1]);
        let mut rhat = num % u64::from(vn[n - 1]);
        while qhat >= base || qhat * u64::from(vn[n - 2]) > ((rhat << 32) | u64::from(un[j + n - 2])) {
            qhat -= 1;
            rhat += u64::from(vn[n - 1]);
            if rhat >= base {
                break;
            }
        }
        let mut borrow = 0i64;
        let mut carry = 0u64;
        for i in 0..n {
            let p = qhat * u64::from(vn[i]) + carry;
            carry = p >> 32;
            let t = i64::from(un[i + j]) - borrow - (p & 0xffff_ffff) as i64;
            un[i + j] = t as u32;
            borrow = i64::from(t < 0);
        }
        let t = i64::from(un[j + n]) - borrow - carry as i64;
        un[j + n] = t as u32;
        if t < 0 {
            qhat -= 1;
            let mut c = 0u64;
            for i in 0..n {
                let sum = u64::from(un[i + j]) + u64::from(vn[i]) + c;
                un[i + j] = sum as u32;
                c = sum >> 32;
            }
            un[j + n] = un[j + n].wrapping_add(c as u32);
        }
        q[j] = qhat as u32;
    }
    (trim(q), shr_bits(&un[..n], s))
}

impl BigInt {
    pub fn zero() -> Self {
        BigInt { negative: false, mag: Vec::new() }
    }

    fn from_parts(negative: bool, mag: Vec<u32>) -> Self {
        let mag = trim(mag);
        let negative = negative && !mag.is_empty();
        BigInt { negative, mag }
    }

    pub fn from_i128(v: i128) -> Self {
        let mut m = v.unsigned_abs();
        let mut mag = Vec::new();
        while m > 0 {
            mag.push(m as u32);
            m >>= 32;
        }
        BigInt::from_parts(v < 0, mag)
    }

    pub fn to_i128(&self) -> Option<i128> {
        if self.mag.len() > 4 {
            return None;
        }
        let mut m: u128 = 0;
        for &limb in self.mag.iter().rev() {
            m = (m << 32) | u128::from(limb);
        }
        if self.negative {
            if m <= i128::MAX as u128 + 1 { Some((m as i128).wrapping_neg()) } else { None }
        } else {
            i128::try_from(m).ok()
        }
    }

    pub fn is_zero(&self) -> bool {
        self.mag.is_empty()
    }

    pub fn is_negative(&self) -> bool {
        self.negative
    }

    /// The number of significant bits of the magnitude.
    pub fn bits(&self) -> u64 {
        match self.mag.last() {
            None => 0,
            Some(top) => (self.mag.len() as u64 - 1) * 32 + u64::from(32 - top.leading_zeros()),
        }
    }

    /// The first 64 bits of the magnitude and by how many bits it is longer. If others than these are set, the last
    /// one is as well, so that the value rounds as the whole number does.
    pub fn leading_bits(&self) -> (u64, i32) {
        let bits = self.bits();
        let Some(skipped) = bits.checked_sub(64) else {
            return (self.mag.iter().rev().fold(0, |sum, limb| (sum << 32) | u64::from(*limb)), 0);
        };
        let (limbs, shift) = ((skipped / 32) as usize, skipped % 32);
        let window = self.mag[limbs..].iter().rev().fold(0u128, |sum, limb| (sum << 32) | u128::from(*limb));
        let is_exact = window & ((1 << shift) - 1) == 0 && self.mag[..limbs].iter().all(|limb| *limb == 0);
        ((window >> shift) as u64 | u64::from(!is_exact), i32::try_from(skipped).unwrap_or(i32::MAX))
    }

    pub fn neg(&self) -> Self {
        BigInt::from_parts(!self.negative, self.mag.clone())
    }

    pub fn add(&self, o: &BigInt) -> BigInt {
        if self.negative == o.negative {
            return BigInt::from_parts(self.negative, add_mag(&self.mag, &o.mag));
        }
        match cmp_mag(&self.mag, &o.mag) {
            Ordering::Equal => BigInt::zero(),
            Ordering::Greater => BigInt::from_parts(self.negative, sub_mag(&self.mag, &o.mag)),
            Ordering::Less => BigInt::from_parts(o.negative, sub_mag(&o.mag, &self.mag)),
        }
    }

    pub fn sub(&self, o: &BigInt) -> BigInt {
        self.add(&o.neg())
    }

    pub fn mul(&self, o: &BigInt) -> BigInt {
        BigInt::from_parts(self.negative != o.negative, mul_mag(&self.mag, &o.mag))
    }

    /// Truncating division: the quotient rounds towards zero and the
    /// remainder has the sign of the dividend. `None` for a zero divisor.
    pub fn divrem(&self, o: &BigInt) -> Option<(BigInt, BigInt)> {
        if o.is_zero() {
            return None;
        }
        let (q, r) = divrem_mag(&self.mag, &o.mag);
        Some((BigInt::from_parts(self.negative != o.negative, q), BigInt::from_parts(self.negative, r)))
    }

    /// `10^n`.
    pub fn pow10(n: u32) -> BigInt {
        let mut result = BigInt::from_i128(1);
        let mut base = BigInt::from_i128(10);
        let mut e = n;
        while e > 0 {
            if e & 1 == 1 {
                result = result.mul(&base);
            }
            e >>= 1;
            if e > 0 {
                base = base.mul(&base);
            }
        }
        result
    }

    /// Parses `[+-]?[0-9]+` (validated by the caller).
    pub fn parse_digits(s: &str) -> Option<BigInt> {
        let (negative, digits) = match s.as_bytes().first() {
            Some(b'-') => (true, &s[1..]),
            Some(b'+') => (false, &s[1..]),
            _ => (false, s),
        };
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let mut mag: Vec<u32> = Vec::new();
        let bytes = digits.as_bytes();
        let first = bytes.len() % 9;
        let mut chunks: Vec<&[u8]> = Vec::new();
        if first > 0 {
            chunks.push(&bytes[..first]);
        }
        chunks.extend(bytes[first..].chunks(9));
        for chunk in chunks {
            let value: u32 = chunk.iter().fold(0u32, |acc, b| acc * 10 + u32::from(b - b'0'));
            let factor = 10u64.pow(chunk.len() as u32);
            let mut carry = u64::from(value);
            for limb in mag.iter_mut() {
                let t = u64::from(*limb) * factor + carry;
                *limb = t as u32;
                carry = t >> 32;
            }
            while carry > 0 {
                mag.push(carry as u32);
                carry >>= 32;
            }
        }
        Some(BigInt::from_parts(negative, mag))
    }

    /// The exact integer value of a finite, integral `f64`.
    pub fn from_f64_integral(f: f64) -> BigInt {
        let bits = f.to_bits();
        let negative = bits >> 63 == 1;
        let exponent = ((bits >> 52) & 0x7ff) as i64;
        let fraction = bits & ((1 << 52) - 1);
        if exponent == 0 {
            return BigInt::zero();
        }
        let mantissa = fraction | (1 << 52);
        let shift = exponent - 1075;
        let base = BigInt::from_i128(i128::from(mantissa));
        let magnitude = if shift >= 0 {
            let mut v = base;
            let mut remaining = shift as u32;
            while remaining > 0 {
                let step = remaining.min(31);
                v = v.mul(&BigInt::from_i128(1i128 << step));
                remaining -= step;
            }
            v
        } else {
            let divisor = BigInt::from_i128(1i128 << (-shift).min(126));
            v_div(&base, &divisor)
        };
        if negative { magnitude.neg() } else { magnitude }
    }
}

fn v_div(a: &BigInt, b: &BigInt) -> BigInt {
    a.divrem(b).map(|(q, _)| q).unwrap_or_else(BigInt::zero)
}

impl Ord for BigInt {
    fn cmp(&self, o: &Self) -> Ordering {
        match (self.negative, o.negative) {
            (false, true) => Ordering::Greater,
            (true, false) => Ordering::Less,
            (false, false) => cmp_mag(&self.mag, &o.mag),
            (true, true) => cmp_mag(&o.mag, &self.mag),
        }
    }
}

impl PartialOrd for BigInt {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

impl fmt::Display for BigInt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.mag.is_empty() {
            return f.write_str("0");
        }
        let mut parts = Vec::new();
        let mut cur = self.mag.clone();
        while !cur.is_empty() {
            let (q, r) = divrem_small(&cur, 1_000_000_000);
            parts.push(r);
            cur = q;
        }
        let mut s = String::new();
        if self.negative {
            s.push('-');
        }
        if let Some((first, rest)) = parts.split_last() {
            s.push_str(&first.to_string());
            for p in rest.iter().rev() {
                s.push_str(&format!("{p:09}"));
            }
        }
        f.write_str(&s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(s: &str) -> BigInt {
        BigInt::parse_digits(s).unwrap()
    }

    /// Deterministic pseudo-random i128 values for cross-checking.
    fn samples() -> Vec<i128> {
        let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut out = vec![0, 1, -1, i128::from(u32::MAX), -i128::from(u32::MAX) - 1, i128::from(u64::MAX)];
        for _ in 0..300 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let shift = x % 100;
            let v = (i128::from(x) << (shift as u32 % 60)) >> (shift as u32 % 7);
            out.push(if x % 3 == 0 { -v } else { v });
        }
        out
    }

    #[test]
    fn matches_i128_arithmetic() {
        let s = samples();
        for &x in &s {
            assert_eq!(BigInt::from_i128(x).to_i128(), Some(x));
            assert_eq!(BigInt::from_i128(x).to_string(), x.to_string());
            for &y in s.iter().take(60) {
                let (bx, by) = (BigInt::from_i128(x), BigInt::from_i128(y));
                if let Some(z) = x.checked_add(y) {
                    assert_eq!(bx.add(&by).to_i128(), Some(z), "{x}+{y}");
                }
                if let Some(z) = x.checked_sub(y) {
                    assert_eq!(bx.sub(&by).to_i128(), Some(z), "{x}-{y}");
                }
                if let Some(z) = x.checked_mul(y) {
                    assert_eq!(bx.mul(&by).to_i128(), Some(z), "{x}*{y}");
                }
                if y != 0 {
                    let (q, r) = bx.divrem(&by).unwrap();
                    assert_eq!(q.to_i128(), Some(x / y), "{x}/{y}");
                    assert_eq!(r.to_i128(), Some(x % y), "{x}%{y}");
                }
                assert_eq!(bx.cmp(&by), x.cmp(&y));
            }
        }
    }

    #[test]
    fn big_values() {
        let x = b("123456789012345678901234567890123456789012345678901234567890");
        let y = b("-987654321098765432109876543210987");
        assert_eq!(x.to_string(), "123456789012345678901234567890123456789012345678901234567890");
        let (q, r) = x.divrem(&y).unwrap();
        assert_eq!(q.mul(&y).add(&r), x);
        let magnitude = |v: &BigInt| if v.is_negative() { v.neg() } else { v.clone() };
        assert!(magnitude(&r) < magnitude(&y));
        assert_eq!(BigInt::pow10(40).to_string(), format!("1{}", "0".repeat(40)));
        assert_eq!(x.to_i128(), None);
        assert_eq!(BigInt::from_f64_integral(1e30).to_string(), "1000000000000000019884624838656");
        assert_eq!(BigInt::from_f64_integral(-3.0).to_string(), "-3");
        assert_eq!(BigInt::from_i128(i128::MIN).to_i128(), Some(i128::MIN));
        let p = BigInt::pow10(100);
        let (q, r) = p.divrem(&BigInt::pow10(37)).unwrap();
        assert_eq!(q, BigInt::pow10(63));
        assert!(r.is_zero());
    }
}
