use std::ops::RangeInclusive;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Limits {
    pub(crate) commits: usize,
    pub(crate) files: usize,
    pub(crate) request: usize,
    pub(crate) listed: usize,
    pub(crate) input: usize,
    pub(crate) article: usize,
    pub(crate) words: RangeInclusive<usize>,
    pub(crate) sources: usize,
}

pub(crate) const LIMITS: Limits =
    Limits { commits: 200, files: 300, request: 600_000, listed: 2_400_000, input: 210_000, article: 80_000, words: 600..=1_400, sources: 4_000 };
const MANY: usize = 10_000;
const SOURCES: usize = 22_000;

impl Limits {
    pub(crate) fn lifted(&self) -> Self {
        Self { commits: MANY, files: MANY, request: usize::MAX, listed: usize::MAX, input: usize::MAX, sources: SOURCES, ..self.clone() }
    }
}

const BYTES_PER_TOKEN: usize = 3;

pub(crate) fn tokens(text: &str) -> usize {
    let plain = text.bytes().filter(u8::is_ascii).count();
    let wide = text.chars().filter(|c| !c.is_ascii()).count();
    plain.div_ceil(BYTES_PER_TOKEN) + (wide * 3).div_ceil(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SMALLEST_INPUT: usize = 272_000;
    const SMALLEST_WINDOW: usize = 400_000;
    const MOST: usize = 128_000;

    #[test]
    fn the_estimate_is_on_the_high_side_and_never_shrinks_when_text_is_added() {
        assert_eq!(tokens(""), 0);
        assert_eq!(tokens("fn main() {}"), 4);
        assert_eq!(tokens("日本語"), 5);
        assert_eq!(tokens("a🙂"), 3);
        let words = "The contour table is read once and kept.";
        assert!(tokens(words) > words.split_whitespace().count());
        assert!(tokens(&format!("{words}{words}")) >= tokens(words) * 2 - 1);
    }

    #[test]
    fn the_limits_leave_room_for_the_article() {
        let words = *LIMITS.words.end();
        assert!(words * 12 < LIMITS.article, "the longest article asked for fits well inside what is accepted");
        assert!(LIMITS.article / BYTES_PER_TOKEN * 3 < LIMITS.input, "and leaves most of a model's room to the material");
        assert!(LIMITS.request / BYTES_PER_TOKEN < LIMITS.input, "plain text meets the byte limit before the model limit");
        assert!(LIMITS.input + MOST <= SMALLEST_WINDOW && LIMITS.input < SMALLEST_INPUT, "the smallest model offered reads it all and has room to answer");
        assert!(LIMITS.listed >= LIMITS.request * 4, "there is plenty to choose from");
        assert!(LIMITS.request < 1024 * 1024, "a patch Git cut short is over the limit by itself");
    }
}
