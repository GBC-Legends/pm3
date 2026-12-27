//! "Did you mean ...?" for mistyped process names.

/// Edit distance (Levenshtein), on chars.
pub fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cur = row[j + 1];
            row[j + 1] = if ca == *cb {
                prev
            } else {
                1 + prev.min(row[j]).min(cur)
            };
            prev = cur;
        }
    }
    row[b.len()]
}

/// The candidate closest to `target`, if it is close enough to be a typo
/// (or contains / is contained in it, ignoring case).
pub fn closest<'a>(target: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let t = target.to_lowercase();
    let limit = (target.chars().count() / 3).clamp(1, 3);
    candidates
        .into_iter()
        .filter_map(|c| {
            let lc = c.to_lowercase();
            let d = distance(&t, &lc);
            let related = lc.contains(&t) || t.contains(&lc);
            (d <= limit || (related && t.len() >= 2)).then_some((d, c))
        })
        .min_by_key(|(d, c)| (*d, c.len()))
        .map(|(_, c)| c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_typos_and_partial_names() {
        let names = ["api", "worker", "web-frontend"];
        assert_eq!(closest("apu", names), Some("api"));
        assert_eq!(closest("wrker", names), Some("worker"));
        assert_eq!(closest("frontend", names), Some("web-frontend"));
        assert_eq!(closest("database", names), None);
        assert_eq!(distance("kitten", "sitting"), 3);
    }
}
