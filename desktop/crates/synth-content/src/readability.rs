//! Flesch-Kincaid grade level, a rough readability check (ports `src/content/readability.ts`; PRD
//! 4.4: "readable by a motivated 14-year-old"). Syllables are estimated, so treat the number as a
//! guide, not a measurement.

/// Estimated syllables in one word: vowel groups after silent endings are stripped.
pub fn count_syllables(word: &str) -> usize {
    let w: Vec<u8> = word.to_lowercase().bytes().filter(u8::is_ascii_lowercase).collect();
    if w.is_empty() {
        return 0;
    }
    if w.len() <= 3 {
        return 1;
    }
    let not_l_vowel = |c: u8| !b"laeiouy".contains(&c);
    // Strip `[^laeiouy]es`, `ed` or `[^laeiouy]e` at the end (the leftmost match wins), then a leading y.
    let n = w.len();
    let mut stem: &[u8] = if w.ends_with(b"es") && not_l_vowel(w[n - 3]) {
        &w[..n - 3]
    } else if w.ends_with(b"ed") || (w.ends_with(b"e") && not_l_vowel(w[n - 2])) {
        &w[..n - 2]
    } else {
        &w
    };
    if let Some(rest) = stem.strip_prefix(b"y") {
        stem = rest;
    }
    // Non-overlapping `[aeiouy]{1,2}` matches: a run of n vowels counts ceil(n / 2).
    let groups: usize = stem.split(|c| !b"aeiouy".contains(c)).map(|run| run.len().div_ceil(2)).sum();
    groups.max(1)
}

/// The Flesch-Kincaid grade of `text`; 0 for text with no words.
pub fn flesch_kincaid_grade(text: &str) -> f64 {
    let sentences = sentence_count(text).max(1);
    let words = words(text);
    if words.is_empty() {
        return 0.0;
    }
    let syllables: usize = words.iter().map(|w| count_syllables(w)).sum();
    let n = words.len() as f64;
    0.39 * (n / sentences as f64) + 11.8 * (syllables as f64 / n) - 15.59
}

/// Runs of `.`, `!` or `?` followed by a space or the end of the text.
fn sentence_count(text: &str) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let is_end = |c: char| matches!(c, '.' | '!' | '?');
    (0..chars.len())
        .filter(|&i| is_end(chars[i]) && chars.get(i + 1).is_none_or(|&c| crate::markdown::is_space(c)))
        .count()
}

/// `[A-Za-z][A-Za-z'’-]*` runs.
fn words(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices() {
        match start {
            Some(s) if !(c.is_ascii_alphabetic() || matches!(c, '\'' | '’' | '-')) => {
                out.push(&text[s..i]);
                start = c.is_ascii_alphabetic().then_some(i);
            }
            None if c.is_ascii_alphabetic() => start = Some(i),
            _ => {}
        }
    }
    if let Some(s) = start {
        out.push(&text[s..]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_syllables_well_enough_for_everyday_and_technical_words() {
        let cases = [
            ("cat", 1),
            ("filter", 2),
            ("synthesiser", 4),
            ("envelope", 3),
            ("oscillator", 4),
            ("harmonic", 3),
            ("the", 1),
            ("made", 1),
            ("wave", 1),
            ("sounds", 1),
            ("frequency", 3),
            ("resonance", 3),
        ];
        for (w, n) in cases {
            let got = count_syllables(w);
            assert!(got.abs_diff(n) <= 1, "{w}: got {got}, want {n}");
        }
        assert_eq!(count_syllables(""), 0);
    }

    #[test]
    fn scores_simple_prose_low_and_dense_prose_high() {
        let simple = "The cat sat on the mat. It was a big cat. The dog ran to the cat.";
        let dense = "Notwithstanding considerable disagreement regarding electromagnetic interference, characteristically sophisticated instrumentation necessitates comprehensive calibration.";
        assert!(flesch_kincaid_grade(simple) < 2.0);
        assert!(flesch_kincaid_grade(dense) > 14.0);
        assert_eq!(flesch_kincaid_grade(""), 0.0);
    }

    #[test]
    fn counts_sentences_and_words_like_the_ts_regexes() {
        assert_eq!(sentence_count("One. Two!! Three?"), 3);
        assert_eq!(sentence_count("v1.5 is a version."), 1);
        assert_eq!(words("It's a well-known 3rd thing"), ["It's", "a", "well-known", "rd", "thing"]);
    }
}
