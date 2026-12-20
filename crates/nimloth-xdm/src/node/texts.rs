//! The values of the nodes of a tree.

/// Small trees keep what they have, as giving it back takes longer than it is worth.
const WORTH_SHRINKING: usize = 16 << 10;

/// Gives back the memory that a vector has too much, if it is a lot.
pub(crate) fn shrink<T>(items: &mut Vec<T>) {
    if (items.capacity() - items.len()) * size_of::<T>() > WORTH_SHRINKING {
        items.shrink_to_fit();
    }
}

/// Texts in one piece of memory, by number. The last one can still grow.
#[derive(Clone, Debug, Default)]
pub(crate) struct Texts {
    text: String,
    /// Where each text ends that is complete. The next one starts there.
    ends: Vec<usize>,
}

impl Texts {
    /// The text with a number.
    pub fn get(&self, index: u32) -> Option<&str> {
        let index = index as usize;
        let end = *self.ends.get(index)?;
        let start = index.checked_sub(1).and_then(|before| self.ends.get(before)).copied().unwrap_or(0);
        self.text.get(start..end)
    }

    /// Reserves memory for as much as `others` have.
    pub fn reserve(&mut self, others: &Texts) {
        self.text.reserve(others.text.len());
        self.ends.reserve(others.ends.len());
    }

    fn open_start(&self) -> usize {
        self.ends.last().copied().unwrap_or(0)
    }

    /// The length of the text that is not complete.
    pub fn open_len(&self) -> usize {
        self.text.len() - self.open_start()
    }

    /// Adds to the text that is not complete.
    pub fn extend(&mut self, text: &str) {
        self.text.push_str(text);
    }

    /// The same for a text that nobody else needs.
    pub fn extend_owned(&mut self, text: String) {
        if self.text.is_empty() { self.text = text } else { self.text.push_str(&text) }
    }

    /// Completes the text and returns its number.
    pub fn complete(&mut self) -> u32 {
        self.ends.push(self.text.len());
        self.ends.len() as u32 - 1
    }

    /// Gives back memory that is not needed any more.
    pub fn shrink(&mut self) {
        if self.text.capacity() - self.text.len() > WORTH_SHRINKING {
            self.text.shrink_to_fit();
        }
        shrink(&mut self.ends);
    }

    /// The length of all texts together.
    pub fn total_len(&self) -> usize {
        self.open_start()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_have_numbers() {
        let mut texts = Texts::default();
        assert_eq!(texts.get(0), None);
        texts.extend_owned("ä".into());
        texts.extend("b");
        assert_eq!((texts.open_len(), texts.total_len()), (3, 0));
        assert_eq!(texts.complete(), 0);
        assert_eq!(texts.complete(), 1);
        texts.extend_owned("c".into());
        assert_eq!(texts.complete(), 2);
        texts.extend("open");
        assert_eq!([0, 1, 2, 3].map(|i| texts.get(i)), [Some("äb"), Some(""), Some("c"), None]);
        assert_eq!(texts.total_len(), 4);
    }
}
