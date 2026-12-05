/// A fuzzy match: higher `score` is better; `at` are the matched character positions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub score: i32,
    pub at: Vec<usize>,
}

/// Matches `query` as a case-insensitive subsequence of `text`. Consecutive letters and
/// letters at the start of a word score higher; shorter text wins ties.
pub fn fuzzy(query: &str, text: &str) -> Option<Match> {
    let q: Vec<char> = query
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(|c| c.to_lowercase())
        .collect();
    if q.is_empty() {
        return Some(Match {
            score: 0,
            at: Vec::new(),
        });
    }
    let t: Vec<char> = text.chars().collect();
    let tl: Vec<char> = text.chars().flat_map(|c| c.to_lowercase()).collect();
    if tl.len() != t.len() {
        // Case folding changed the length (rare); fall back to a plain contains check.
        return text
            .to_lowercase()
            .contains(&q.iter().collect::<String>())
            .then(|| Match {
                score: 1,
                at: Vec::new(),
            });
    }
    // Greedy left-to-right, but prefer a word start when one is available later.
    let mut at = Vec::with_capacity(q.len());
    let mut score = 0i32;
    let mut pos = 0usize;
    let mut prev: Option<usize> = None;
    for &qc in &q {
        let mut found = None;
        let mut i = pos;
        while i < tl.len() {
            if tl[i] == qc {
                let word_start = i == 0 || !t[i - 1].is_alphanumeric();
                if word_start {
                    found = Some(i);
                    break;
                }
                if found.is_none() {
                    found = Some(i);
                }
                // Keep looking only for a word start; otherwise stay with the first hit.
                if prev.is_some_and(|p| p + 1 == i) {
                    break;
                }
            }
            i += 1;
        }
        let i = found?;
        score += 10;
        if prev.is_some_and(|p| p + 1 == i) {
            score += 15;
        }
        if i == 0 || !t[i - 1].is_alphanumeric() {
            score += 12;
        }
        score -= (i - prev.map_or(0, |p| p + 1)).min(10) as i32;
        at.push(i);
        prev = Some(i);
        pos = i + 1;
    }
    score -= (t.len() as i32) / 8;
    Some(Match { score, at })
}
