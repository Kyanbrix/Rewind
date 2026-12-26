//! A typed password that is overwritten in memory when it is no longer needed.

use egui::{TextBuffer, text::CharIndex};
use std::{any::TypeId, ops::Range};
use zeroize::Zeroize;

/// Longest password in characters. The space for it is reserved at once, because growing would
/// leave old copies in memory.
pub const MAX_CHARS: usize = 64;
const MAX_BYTES: usize = MAX_CHARS * 4;

pub struct Secret(String);

impl Default for Secret {
    fn default() -> Self {
        Self(String::with_capacity(MAX_BYTES))
    }
}

impl Secret {
    pub fn copy(&self) -> Self {
        let mut copy = Self::default();
        copy.0.push_str(&self.0);
        copy
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn wipe(&mut self) {
        self.0.zeroize();
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for Secret {
    fn from(text: &str) -> Self {
        let mut secret = Self::default();
        secret.0.push_str(text);
        secret
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.wipe();
    }
}

impl TextBuffer for Secret {
    fn is_mutable(&self) -> bool {
        true
    }

    fn as_str(&self) -> &str {
        &self.0
    }

    fn insert_text(&mut self, text: &str, at: CharIndex) -> usize {
        if self.0.len() + text.len() > MAX_BYTES || text.contains(['\r', '\n']) {
            return 0;
        }
        let at = self.byte_index_from_char_index(at);
        self.0.insert_str(at.0, text);
        text.chars().count()
    }

    fn delete_char_range(&mut self, range: Range<CharIndex>) {
        let from = self.byte_index_from_char_index(range.start);
        let to = self.byte_index_from_char_index(range.end);
        self.0.replace_range(from.0..to.0, "");
    }

    fn type_id(&self) -> TypeId {
        TypeId::of::<Self>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_edits_in_place_and_never_moves() {
        let mut s = Secret::default();
        let start = s.0.as_ptr();
        assert_eq!(s.insert_text("añb", CharIndex(0)), 3);
        assert_eq!(s.insert_text("X", CharIndex(2)), 1);
        assert_eq!(s.as_str(), "añXb");
        s.delete_char_range(CharIndex(1)..CharIndex(3));
        assert_eq!(s.as_str(), "ab");
        assert_eq!(s.insert_text(&"x".repeat(MAX_BYTES), CharIndex(0)), 0);
        s.insert_text(&"😀".repeat(MAX_CHARS - 1), CharIndex(0));
        assert_eq!(s.0.as_ptr(), start);
    }

    #[test]
    fn a_new_line_cannot_end_the_password_early() {
        let mut s = Secret::default();
        assert_eq!(s.insert_text("abc\ndef", CharIndex(0)), 0);
        assert!(s.is_empty());
    }

    #[test]
    fn wiping_overwrites_the_memory() {
        let mut s = Secret::from("owner password");
        let start = s.0.as_ptr();
        s.wipe();
        assert!(s.is_empty());
        // SAFETY: the buffer is still owned by `s`, and its first bytes were written above.
        let left = unsafe { std::slice::from_raw_parts(start, 14) };
        assert_eq!(left, [0; 14]);
    }
}
