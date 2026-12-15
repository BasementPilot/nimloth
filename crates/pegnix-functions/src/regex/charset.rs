//! Sets of characters as sorted, disjoint, non-adjacent code point ranges.

const MAX: u32 = 0x10FFFF;

/// A set of Unicode code points.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CharSet {
    ranges: Vec<(u32, u32)>,
}

impl CharSet {
    pub(crate) fn empty() -> Self {
        Self::default()
    }

    pub(crate) fn from_ranges(mut ranges: Vec<(u32, u32)>) -> Self {
        ranges.sort_unstable();
        let mut out: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
        for (a, b) in ranges {
            match out.last_mut() {
                Some(last) if a <= last.1.saturating_add(1) => last.1 = last.1.max(b),
                _ => out.push((a, b)),
            }
        }
        Self { ranges: out }
    }

    pub(crate) fn single(c: char) -> Self {
        let c = u32::from(c);
        Self { ranges: vec![(c, c)] }
    }

    pub(crate) fn range(a: char, b: char) -> Self {
        Self { ranges: vec![(u32::from(a), u32::from(b))] }
    }

    pub(crate) fn contains(&self, c: char) -> bool {
        let c = u32::from(c);
        let i = self.ranges.partition_point(|(a, _)| *a <= c);
        i.checked_sub(1).and_then(|i| self.ranges.get(i)).is_some_and(|(_, b)| c <= *b)
    }

    pub(crate) fn union(&self, other: &Self) -> Self {
        let mut all = self.ranges.clone();
        all.extend_from_slice(&other.ranges);
        Self::from_ranges(all)
    }

    pub(crate) fn complement(&self) -> Self {
        let mut out = Vec::with_capacity(self.ranges.len() + 1);
        let mut next = 0u32;
        for (a, b) in &self.ranges {
            if *a > next {
                out.push((next, a - 1));
            }
            next = b + 1;
        }
        if next <= MAX {
            out.push((next, MAX));
        }
        Self { ranges: out }
    }

    pub(crate) fn subtract(&self, other: &Self) -> Self {
        self.intersect(&other.complement())
    }

    pub(crate) fn intersect(&self, other: &Self) -> Self {
        let mut out = Vec::new();
        let (mut i, mut j) = (0, 0);
        while let (Some(&(a1, b1)), Some(&(a2, b2))) = (self.ranges.get(i), other.ranges.get(j)) {
            let (lo, hi) = (a1.max(a2), b1.min(b2));
            if lo <= hi {
                out.push((lo, hi));
            }
            if b1 < b2 { i += 1 } else { j += 1 }
        }
        Self { ranges: out }
    }

    /// The set extended by every character related to one of its members
    /// by default case mappings (for case-insensitive matching).
    pub(crate) fn case_closure(&self) -> Self {
        let mut extra = Vec::new();
        for (c, variants) in case_table() {
            if self.contains(*c) {
                extra.extend(variants.iter().map(|v| (u32::from(*v), u32::from(*v))));
            }
        }
        if extra.is_empty() { self.clone() } else { self.union(&Self::from_ranges(extra)) }
    }
}

/// Whether two characters are case-variants (F&O 3.1 §5.6.2): their
/// `fn:lower-case` or their `fn:upper-case` forms are equal.
pub(crate) fn are_case_variants(a: char, b: char) -> bool {
    a.to_lowercase().eq(b.to_lowercase()) || a.to_uppercase().eq(b.to_uppercase())
}

/// Every character that has case-variants, with those variants.
fn case_table() -> &'static [(char, Vec<char>)] {
    static TABLE: std::sync::OnceLock<Vec<(char, Vec<char>)>> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        use std::collections::{BTreeSet, HashMap};
        // Characters changed by a mapping, and the targets of the mappings.
        let mut cased = BTreeSet::new();
        for c in (0..=MAX).filter_map(char::from_u32) {
            for mapped in [c.to_lowercase().collect::<Vec<_>>(), c.to_uppercase().collect()] {
                if mapped != [c] {
                    cased.insert(c);
                    if let [target] = mapped[..] {
                        cased.insert(target);
                    }
                }
            }
        }
        let mut by_lower: HashMap<String, Vec<char>> = HashMap::new();
        let mut by_upper: HashMap<String, Vec<char>> = HashMap::new();
        for c in &cased {
            by_lower.entry(c.to_lowercase().collect()).or_default().push(*c);
            by_upper.entry(c.to_uppercase().collect()).or_default().push(*c);
        }
        cased
            .iter()
            .map(|c| {
                let mut variants = by_lower.get(&c.to_lowercase().collect::<String>()).cloned().unwrap_or_default();
                variants.extend(by_upper.get(&c.to_uppercase().collect::<String>()).into_iter().flatten());
                variants.retain(|v| v != c);
                (*c, variants)
            })
            .collect()
    })
}

impl CharSet {
    /// The ranges of the set.
    pub(crate) fn ranges(&self) -> &[(u32, u32)] {
        &self.ranges
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_algebra() {
        let az = CharSet::range('a', 'z');
        let vowels = CharSet::from_ranges(vec![(97, 97), (101, 101), (105, 105), (111, 111), (117, 117)]);
        let consonants = az.subtract(&vowels);
        assert!(consonants.contains('b') && !consonants.contains('a') && !consonants.contains('A'));
        let not = az.complement();
        assert!(not.contains('A') && !not.contains('q') && not.contains('\u{10FFFF}'));
        assert_eq!(not.complement(), az);
        let k = CharSet::single('k').case_closure();
        assert!(k.contains('K') && k.contains('\u{212A}') && !k.contains('j'));
        let q = CharSet::single('Q').case_closure().complement();
        assert!(!q.contains('q') && !q.contains('Q') && q.contains('r'));
    }
}
