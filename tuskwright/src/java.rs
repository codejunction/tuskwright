//! Java library behavior the output depends on: `String.hashCode`, `HashMap` iteration
//! order and `String.compareTo`.

use std::cmp::Ordering;

/// `String.hashCode()` over UTF-16 code units.
pub fn string_hash(s: &str) -> i32 {
    s.encode_utf16()
        .fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(i32::from(c)))
}

/// Bucket index of a key in a `HashMap` of `capacity` buckets.
fn bucket(h: i32, capacity: usize) -> usize {
    let h = h as u32;
    let spread = h ^ (h >> 16);
    (spread as usize) & (capacity - 1)
}

/// The capacity a default `HashMap` reaches after `n` insertions (load factor 0.75).
fn capacity_for(n: usize) -> usize {
    let mut cap = 16;
    while n > cap * 3 / 4 {
        cap *= 2;
    }
    cap
}

/// Iteration order of a `HashMap<String, V>` filled in `entries` order (no removals).
/// Buckets in index order; within a bucket, insertion order.
pub fn hash_order<V>(entries: &[(String, V)]) -> Vec<(&str, &V)> {
    let cap = capacity_for(entries.len());
    let mut idx: Vec<usize> = (0..entries.len()).collect();
    idx.sort_by_key(|&i| (bucket(string_hash(&entries[i].0), cap), i));
    idx.into_iter()
        .map(|i| (entries[i].0.as_str(), &entries[i].1))
        .collect()
}

/// `String.compareTo`: UTF-16 code unit order.
pub fn compare_strings(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_matches_java() {
        assert_eq!(string_hash("hello"), 99_162_322);
        assert_eq!(string_hash(""), 0);
        let e = vec![("b".to_owned(), 1), ("a".to_owned(), 2)];
        let order: Vec<&str> = hash_order(&e).into_iter().map(|(k, _)| k).collect();
        assert_eq!(order, ["a", "b"]);
    }
}
