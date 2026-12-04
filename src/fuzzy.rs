pub fn matches(text: &str, pattern: &str) -> bool {
    match_positions(text, pattern).is_some()
}

// Higher scores sort first: a prefix beats a later match, a contiguous
// run beats scattered chars, a word or camelCase boundary beats a
// mid-word hit, and the shorter name wins ties.
pub fn score(text: &str, pattern: &str) -> Option<i64> {
    let positions = match_positions(text, pattern)?;
    let chars: Vec<char> = text.chars().collect();
    let mut score = 0;

    let first = positions.first().copied().unwrap_or(0);
    if first == 0 {
        score += 100;
    }
    for pair in positions.windows(2) {
        if pair[1] == pair[0] + 1 {
            score += 10;
        }
    }
    for &position in &positions {
        if position == 0 {
            continue;
        }
        let previous = chars[position - 1];
        let current = chars[position];
        let boundary = matches!(previous, '-' | '_' | ' ' | '.' | '/' | ':')
            || (previous.is_lowercase() && current.is_uppercase());
        if boundary {
            score += 5;
        }
    }

    score -= first as i64;
    score -= (chars.len() / 8) as i64;
    Some(score)
}

pub fn match_positions(text: &str, pattern: &str) -> Option<Vec<usize>> {
    let text: Vec<char> = text.chars().map(lowercase_char).collect();
    let pattern: Vec<char> = pattern.chars().map(lowercase_char).collect();

    let mut positions = Vec::with_capacity(pattern.len());
    let mut search_from = 0;
    for wanted in pattern {
        let found = text[search_from..]
            .iter()
            .position(|c| *c == wanted)
            .map(|offset| search_from + offset)?;
        positions.push(found);
        search_from = found + 1;
    }
    Some(positions)
}

// Lowercases one char at a time so match positions stay aligned with
// the original text.
fn lowercase_char(character: char) -> char {
    character.to_lowercase().next().unwrap_or(character)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_subsequences_case_insensitively() {
        assert!(matches("assemble", "asm"));
        assert!(matches("assemble", "ASM"));
        assert!(matches("clean", "cn"));
        assert!(matches("anything", ""));
    }

    #[test]
    fn rejects_non_subsequences() {
        assert!(!matches("assemble", "build"));
        assert!(!matches("clean", "nlc"));
        assert!(!matches("build", "x"));
    }

    #[test]
    fn reports_match_positions_for_highlighting() {
        assert_eq!(match_positions("clean", "cn"), Some(vec![0, 4]));
        assert_eq!(match_positions("Hello", "lo"), Some(vec![2, 4]));
        assert_eq!(match_positions("build", ""), Some(vec![]));
    }

    #[test]
    fn positions_return_none_without_a_match() {
        assert_eq!(match_positions("clean", "nl"), None);
    }

    #[test]
    fn ranks_prefix_and_contiguous_matches_first() {
        let shell = score("shell", "hel").unwrap();
        let hello = score("hello", "hel").unwrap();
        assert!(hello > shell, "a prefix match outranks a mid-word match");

        let scattered = score("deployDummyDev", "dd").unwrap();
        let contiguous = score("downloadDeps", "do").unwrap();
        assert!(
            contiguous > scattered,
            "a contiguous run outranks scattered chars"
        );
    }

    #[test]
    fn shorter_names_win_ties() {
        let long = score("downloadDependenciesVerbose", "down").unwrap();
        let short = score("downloadDeps", "down").unwrap();
        assert!(short > long, "the shorter name wins between equal matches");
    }

    #[test]
    fn score_requires_a_match() {
        assert_eq!(score("clean", "nl"), None);
    }
}
