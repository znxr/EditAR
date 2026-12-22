use std::ops::Range;

pub(super) const BULLET: char = '•';

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Selection {
    pub range: Range<usize>,
    pub reversed: bool,
}

impl Selection {
    pub fn cursor(&self) -> usize {
        if self.reversed {
            self.range.start
        } else {
            self.range.end
        }
    }

    pub fn anchor(&self) -> usize {
        if self.reversed {
            self.range.end
        } else {
            self.range.start
        }
    }

    pub fn is_empty(&self) -> bool {
        self.range.is_empty()
    }

    pub fn collapse(&mut self, offset: usize) {
        self.range = offset..offset;
        self.reversed = false;
    }

    pub fn select_to(&mut self, offset: usize) {
        self.set(self.anchor(), offset);
    }

    pub fn set(&mut self, anchor: usize, cursor: usize) {
        if cursor < anchor {
            self.range = cursor..anchor;
            self.reversed = true;
        } else {
            self.range = anchor..cursor;
            self.reversed = false;
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CharKind {
    Space,
    Word,
    Punct,
}

fn kind(ch: char) -> CharKind {
    if ch.is_whitespace() {
        CharKind::Space
    } else if ch.is_alphanumeric() || ch == '_' {
        CharKind::Word
    } else {
        CharKind::Punct
    }
}

fn is_combining(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0300..=0x036F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x200D
            | 0x20D0..=0x20FF
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
            | 0x1F3FB..=0x1F3FF
            | 0xE0100..=0xE01EF
    )
}

pub(super) fn prev_boundary(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while let Some(ch) = text[..offset].chars().next_back() {
        offset -= ch.len_utf8();
        let joined = text[..offset].ends_with('\u{200D}');
        if !is_combining(ch) && !joined {
            break;
        }
    }
    offset
}

pub(super) fn next_boundary(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    let mut chars = text[offset..].chars().peekable();
    let Some(first) = chars.next() else {
        return offset;
    };
    offset += first.len_utf8();
    let mut joining = first == '\u{200D}';
    while let Some(&ch) = chars.peek() {
        if !is_combining(ch) && !joining {
            break;
        }
        joining = ch == '\u{200D}';
        offset += ch.len_utf8();
        chars.next();
    }
    offset
}

pub(super) fn prev_word_start(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    let mut current = None;
    while let Some(ch) = text[..offset].chars().next_back() {
        let ch_kind = kind(ch);
        match current {
            None if ch_kind == CharKind::Space => {}
            None => current = Some(ch_kind),
            Some(current) if current != ch_kind => break,
            Some(_) => {}
        }
        offset -= ch.len_utf8();
    }
    offset
}

pub(super) fn next_word_end(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    let mut current = None;
    for ch in text[offset..].chars() {
        let ch_kind = kind(ch);
        match current {
            None if ch_kind == CharKind::Space => {}
            None => current = Some(ch_kind),
            Some(current) if current != ch_kind => break,
            Some(_) => {}
        }
        offset += ch.len_utf8();
    }
    offset
}

pub(super) fn word_range(text: &str, offset: usize) -> Range<usize> {
    let offset = offset.min(text.len());
    let after = text[offset..].chars().next();
    let before = text[..offset].chars().next_back();
    let target = match (before, after) {
        (_, Some(ch)) if ch != '\n' && kind(ch) != CharKind::Space => kind(ch),
        (Some(ch), _) if ch != '\n' && kind(ch) != CharKind::Space => kind(ch),
        (_, Some(ch)) if ch != '\n' => kind(ch),
        (Some(ch), _) if ch != '\n' => kind(ch),
        _ => return offset..offset,
    };
    let same = |ch: char| ch != '\n' && kind(ch) == target;
    let start = text[..offset]
        .char_indices()
        .rev()
        .take_while(|&(_, ch)| same(ch))
        .last()
        .map_or(offset, |(ix, _)| ix);
    let end = text[offset..]
        .char_indices()
        .take_while(|&(_, ch)| same(ch))
        .last()
        .map_or(offset, |(ix, ch)| offset + ix + ch.len_utf8());
    start..end
}

pub(super) fn line_start(text: &str, offset: usize) -> usize {
    let offset = offset.min(text.len());
    text[..offset].rfind('\n').map_or(0, |ix| ix + 1)
}

pub(super) fn line_end(text: &str, offset: usize) -> usize {
    let offset = offset.min(text.len());
    text[offset..]
        .find('\n')
        .map_or(text.len(), |ix| offset + ix)
}

pub(super) fn line_range(text: &str, offset: usize) -> Range<usize> {
    let start = line_start(text, offset);
    let end = line_end(text, offset);
    let end = if end < text.len() { end + 1 } else { end };
    start..end
}

pub(super) fn normalize(text: &str, multiline: bool) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    if multiline {
        text
    } else {
        text.replace('\n', " ")
    }
}

pub(super) fn to_utf16(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())]
        .chars()
        .map(char::len_utf16)
        .sum()
}

pub(super) fn from_utf16(text: &str, offset: usize) -> usize {
    let mut utf16 = 0;
    for (ix, ch) in text.char_indices() {
        if utf16 >= offset {
            return ix;
        }
        utf16 += ch.len_utf16();
    }
    text.len()
}

pub(super) fn mask(text: &str) -> String {
    text.chars().map(|_| BULLET).collect()
}

pub(super) fn to_masked(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())].chars().count() * BULLET.len_utf8()
}

pub(super) fn from_masked(text: &str, offset: usize) -> usize {
    let chars = offset / BULLET.len_utf8();
    text.char_indices()
        .nth(chars)
        .map_or(text.len(), |(ix, _)| ix)
}

pub(super) fn wrap_line<X: Fn(usize) -> f32>(
    text: &str,
    width: f32,
    x_for: X,
) -> Vec<Range<usize>> {
    let mut rows = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let origin = x_for(start);
        let mut fit = start;
        let mut last_break = None;
        let mut seen_word = false;
        for (ix, ch) in text[start..].char_indices() {
            let end = start + ix + ch.len_utf8();
            if x_for(end) - origin > width && fit > start {
                break;
            }
            fit = end;
            if !ch.is_whitespace() {
                seen_word = true;
            } else if seen_word {
                last_break = Some(end);
            }
        }
        if fit >= text.len() {
            rows.push(start..text.len());
            break;
        }
        let next = text[fit..].chars().next();
        let end = match last_break {
            Some(end) if next.is_some_and(|ch| !ch.is_whitespace()) => end,
            _ => fit,
        };
        let end = text[end..]
            .char_indices()
            .take_while(|&(_, ch)| ch == ' ')
            .last()
            .map_or(end, |(ix, ch)| end + ix + ch.len_utf8());
        rows.push(start..end);
        start = end;
    }
    if rows.is_empty() {
        rows.push(0..0);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_extends_and_reverses() {
        let mut selection = Selection::default();
        selection.collapse(5);
        selection.select_to(8);
        assert_eq!(selection.range, 5..8);
        assert_eq!(selection.cursor(), 8);
        selection.select_to(2);
        assert_eq!(selection.range, 2..5);
        assert!(selection.reversed);
        assert_eq!(selection.cursor(), 2);
        assert_eq!(selection.anchor(), 5);
        selection.set(4, 1);
        assert_eq!(selection.range, 1..4);
        assert_eq!(selection.cursor(), 1);
        selection.collapse(3);
        assert!(selection.is_empty());
    }

    #[test]
    fn boundaries_respect_utf8() {
        let text = "añ€😀b";
        assert_eq!(next_boundary(text, 0), 1);
        assert_eq!(next_boundary(text, 1), 3);
        assert_eq!(next_boundary(text, 3), 6);
        assert_eq!(next_boundary(text, 6), 10);
        assert_eq!(next_boundary(text, 10), 11);
        assert_eq!(next_boundary(text, 11), 11);
        assert_eq!(prev_boundary(text, 11), 10);
        assert_eq!(prev_boundary(text, 10), 6);
        assert_eq!(prev_boundary(text, 6), 3);
        assert_eq!(prev_boundary(text, 0), 0);
    }

    #[test]
    fn boundaries_skip_combining_marks() {
        let text = "e\u{301}x";
        assert_eq!(next_boundary(text, 0), 3);
        assert_eq!(prev_boundary(text, 3), 0);
        let family = "👨\u{200D}👩!";
        let end = family.len() - 1;
        assert_eq!(next_boundary(family, 0), end);
        assert_eq!(prev_boundary(family, end), 0);
    }

    #[test]
    fn word_motion() {
        let text = "select foo.bar  from baz";
        assert_eq!(next_word_end(text, 0), 6);
        assert_eq!(next_word_end(text, 6), 10);
        assert_eq!(next_word_end(text, 10), 11);
        assert_eq!(next_word_end(text, 11), 14);
        assert_eq!(next_word_end(text, 14), 20);
        assert_eq!(next_word_end(text, text.len()), text.len());
        assert_eq!(prev_word_start(text, text.len()), 21);
        assert_eq!(prev_word_start(text, 21), 16);
        assert_eq!(prev_word_start(text, 16), 11);
        assert_eq!(prev_word_start(text, 11), 10);
        assert_eq!(prev_word_start(text, 10), 7);
        assert_eq!(prev_word_start(text, 3), 0);
        assert_eq!(prev_word_start(text, 0), 0);
    }

    #[test]
    fn word_motion_unicode() {
        let text = "año über";
        assert_eq!(next_word_end(text, 0), 4);
        assert_eq!(prev_word_start(text, text.len()), 5);
    }

    #[test]
    fn word_range_under_cursor() {
        let text = "hello world.x\nnext";
        assert_eq!(word_range(text, 2), 0..5);
        assert_eq!(word_range(text, 5), 0..5);
        assert_eq!(word_range(text, 6), 6..11);
        assert_eq!(word_range(text, 11), 11..12);
        assert_eq!(word_range(text, 14), 14..18);
        assert_eq!(word_range("a   b", 2), 1..4);
        assert_eq!(word_range("", 0), 0..0);
    }

    #[test]
    fn lines() {
        let text = "one\ntwo\n\nfour";
        assert_eq!(line_start(text, 5), 4);
        assert_eq!(line_end(text, 5), 7);
        assert_eq!(line_start(text, 8), 8);
        assert_eq!(line_end(text, 8), 8);
        assert_eq!(line_range(text, 1), 0..4);
        assert_eq!(line_range(text, 11), 9..13);
        assert_eq!(line_start(text, 0), 0);
        assert_eq!(line_end(text, text.len()), text.len());
    }

    #[test]
    fn normalizes_newlines() {
        assert_eq!(normalize("a\r\nb\rc\nd", true), "a\nb\nc\nd");
        assert_eq!(normalize("a\r\nb\nc", false), "a b c");
    }

    #[test]
    fn utf16_round_trip() {
        let text = "a😀ñ";
        assert_eq!(to_utf16(text, 0), 0);
        assert_eq!(to_utf16(text, 1), 1);
        assert_eq!(to_utf16(text, 5), 3);
        assert_eq!(to_utf16(text, text.len()), 4);
        assert_eq!(from_utf16(text, 3), 5);
        assert_eq!(from_utf16(text, 4), text.len());
        assert_eq!(from_utf16(text, 99), text.len());
    }

    #[test]
    fn masking_maps_offsets() {
        let text = "pä$s";
        let masked = mask(text);
        assert_eq!(masked.chars().count(), 4);
        assert_eq!(to_masked(text, 3), 2 * BULLET.len_utf8());
        assert_eq!(from_masked(text, 2 * BULLET.len_utf8()), 3);
        assert_eq!(from_masked(text, masked.len()), text.len());
    }

    #[test]
    fn wraps_at_word_boundaries() {
        let mono = |ix: usize| ix as f32;
        let text = "hello brave new world";
        assert_eq!(wrap_line(text, 10., mono), vec![0..6, 6..16, 16..21]);
        assert_eq!(wrap_line("hello world", 5., mono), vec![0..6, 6..11]);
        assert_eq!(wrap_line("abcdefghij", 4., mono), vec![0..4, 4..8, 8..10]);
        assert_eq!(wrap_line("", 10., mono), vec![0..0]);
        assert_eq!(wrap_line("short", 10., mono), vec![0..5]);
        assert_eq!(wrap_line("ab", 0., mono), vec![0..1, 1..2]);
    }
}
