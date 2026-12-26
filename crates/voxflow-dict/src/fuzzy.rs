/// Computes character-level Levenshtein edit distance in `O(min(M, N))` space.
pub fn levenshtein_chars(a: &[char], b: &[char]) -> usize {
    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr = vec![0_usize; b.len() + 1];

    for (i, &ca) in a.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        core::mem::swap(&mut prev, &mut curr);
    }
    prev[b.len()]
}

/// Computes normalized Levenshtein edit distance (`[0.0, 1.0]`, where `0.0` is identical)
/// over ASCII-lowercased alphanumerics.
pub fn normalized_alnum_distance(a: &str, b: &str) -> f32 {
    let ac: Vec<char> = a
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    let bc: Vec<char> = b
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();

    let max_len = ac.len().max(bc.len());
    if max_len == 0 {
        return 0.0;
    }
    (levenshtein_chars(&ac, &bc) as f32) / (max_len as f32)
}

/// Returns `true` if `word` (lowercased) is a common English lexical word that should not
/// be mutated as a single 1-gram by relaxed fuzzy dictionary thresholds.
pub fn is_common_english_word(word_lower: &str) -> bool {
    const COMMON: &[&str] = &[
        "a", "an", "and", "are", "as", "ask", "at", "be", "before", "best", "but", "by", "call",
        "can", "charge", "check", "code", "commit", "committing", "could", "custom", "data",
        "database", "deck", "did", "do", "does", "don't", "drop", "expires", "feedback", "file",
        "files", "first", "flow", "for", "free", "from", "grab", "had", "has", "have", "hey", "hi",
        "hop", "how", "i", "if", "in", "into", "is", "it", "it's", "just", "key", "let's", "like",
        "line", "main", "make", "migrate", "need", "new", "no", "noon", "not", "of", "oh", "on",
        "or", "over", "pass", "pipeline", "plus", "questions", "quick", "quote", "ramen",
        "refactor", "release", "returns", "roadmap", "rotate", "run", "second", "send", "sending",
        "shader", "should", "so", "soup", "staging", "start", "struct", "takes", "target", "test",
        "tested", "thanks", "that", "the", "third", "thread", "to", "tomorrow", "totally", "trims",
        "trailing", "two", "under", "wait", "we", "webhook", "what", "when", "whenever", "whether",
        "with", "work", "yeah", "yet", "you", "you're", "your",
    ];
    COMMON.binary_search(&word_lower).is_ok() || COMMON.contains(&word_lower)
}
