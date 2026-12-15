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
        let (members, groups) = case_groups();
        let mut extra = Vec::new();
        for (cp, group) in members {
            if char::from_u32(*cp).is_some_and(|c| self.contains(c)) {
                if let Some(g) = groups.get(*group) {
                    extra.extend(g.iter().map(|m| (*m, *m)));
                }
            }
        }
        if extra.is_empty() { self.clone() } else { self.union(&Self::from_ranges(extra)) }
    }
}

type CaseGroups = (Vec<(u32, usize)>, Vec<Vec<u32>>);

/// Equivalence classes of characters under simple case mappings: every
/// cased character with the index of its class, and the classes.
fn case_groups() -> &'static CaseGroups {
    static GROUPS: std::sync::OnceLock<CaseGroups> = std::sync::OnceLock::new();
    GROUPS.get_or_init(|| {
        let mut ids: std::collections::BTreeMap<u32, usize> = std::collections::BTreeMap::new();
        let mut groups: Vec<Vec<u32>> = Vec::new();
        for c in (0..=MAX).filter_map(char::from_u32) {
            let variants = case_variants(c);
            if variants.iter().all(|v| *v == c) {
                continue;
            }
            // Merge the classes of `c` and all its variants.
            let mut target: Option<usize> = None;
            for v in variants {
                let cp = u32::from(v);
                match (ids.get(&cp).copied(), target) {
                    (Some(g), None) => target = Some(g),
                    (Some(g), Some(t)) if g != t => {
                        let moved = std::mem::take(&mut groups[g]);
                        for m in &moved {
                            ids.insert(*m, t);
                        }
                        groups[t].extend(moved);
                    }
                    _ => {}
                }
            }
            let t = target.unwrap_or_else(|| {
                groups.push(Vec::new());
                groups.len() - 1
            });
            for v in variants {
                let cp = u32::from(v);
                if ids.get(&cp) != Some(&t) {
                    ids.insert(cp, t);
                    groups[t].push(cp);
                }
            }
        }
        (ids.into_iter().collect(), groups)
    })
}

fn single_lower(c: char) -> char {
    let mut it = c.to_lowercase();
    match (it.next(), it.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}

fn single_upper(c: char) -> char {
    let mut it = c.to_uppercase();
    match (it.next(), it.next()) {
        (Some(u), None) => u,
        _ => c,
    }
}

/// Characters related to `c` by simple (single-character) default case
/// mappings, including `c` itself.
pub(crate) fn case_variants(c: char) -> [char; 5] {
    let (l, u) = (single_lower(c), single_upper(c));
    [c, l, u, single_upper(l), single_lower(u)]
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
