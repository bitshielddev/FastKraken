use std::ops::Range;

const JOINER: char = '\u{200d}';
const PARTING: char = '\u{200c}';

pub(crate) fn unseen(c: char) -> bool {
    matches!(
        c as u32,
        0xad | 0x34f
            | 0x61c
            | 0x115f..=0x1160
            | 0x17b4..=0x17b5
            | 0x180b..=0x180f
            | 0x200b..=0x200f
            | 0x202a..=0x202e
            | 0x2060..=0x206f
            | 0x3164
            | 0xfe00..=0xfe0f
            | 0xfeff
            | 0xffa0
            | 0xfff0..=0xfffb
            | 0x13430..=0x13440
            | 0x1bca0..=0x1bca3
            | 0x1d173..=0x1d17a
            | 0xe0000..=0xe0fff
    )
}

fn pictured(c: char) -> bool {
    matches!(
        c as u32,
        0xa9 | 0xae
            | 0x203c
            | 0x2049
            | 0x2122
            | 0x2139
            | 0x2194..=0x21aa
            | 0x231a..=0x23ff
            | 0x24c2
            | 0x25aa..=0x25fe
            | 0x2600..=0x27bf
            | 0x2934..=0x2935
            | 0x2b05..=0x2b55
            | 0x3030
            | 0x303d
            | 0x3297
            | 0x3299
            | 0x1f000..=0x1faff
    )
}

fn toned(c: char) -> bool {
    matches!(c as u32, 0x1f3fb..=0x1f3ff)
}

fn joins(c: char) -> bool {
    let letter = matches!(c as u32, 0x600..=0x7ff | 0x840..=0x8ff | 0x900..=0xdff | 0x1800..=0x18af | 0xa840..=0xa877 | 0xfb50..=0xfdff | 0xfe70..=0xfefe);
    letter && !unseen(c) && !c.is_numeric() && !c.is_ascii_punctuation()
}

fn spelled(before: &[char], c: char, next: Option<char>) -> bool {
    let Some(&last) = before.last() else { return false };
    match c {
        '\u{fe0f}' | '\u{fe0e}' if pictured(last) => true,
        '\u{fe0f}' => (last.is_ascii_digit() || matches!(last, '#' | '*')) && next == Some('\u{20e3}'),
        JOINER if next.is_some_and(pictured) => {
            let base = before.iter().rev().find(|c| !matches!(**c, '\u{fe0f}') && !toned(**c));
            base.is_some_and(|base| pictured(*base))
        }
        JOINER | PARTING => joins(last) && next.is_some_and(joins),
        _ => false,
    }
}

pub(super) fn hidden(text: &str) -> Vec<Range<usize>> {
    if text.is_ascii() {
        return Vec::new();
    }
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let letters: Vec<char> = chars.iter().map(|(_, c)| *c).collect();
    let marked = |at: &usize| unseen(letters[*at]) && !spelled(&letters[at.saturating_sub(3)..*at], letters[*at], letters.get(at + 1).copied());
    (0..chars.len()).filter(marked).map(|at| chars[at].0..chars[at].0 + chars[at].1.len_utf8()).collect()
}
