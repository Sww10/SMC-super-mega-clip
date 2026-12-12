//! Version numbers like "3.0.1" or "3.1.0-beta.2".

/// Is `other` newer than `mine`? Something that is not a version is never newer.
pub fn is_newer(other: &str, mine: &str) -> bool {
    matches!((parts(other), parts(mine)), (Some(o), Some(m)) if o > m)
}

/// The three numbers, then whether it is final (a beta comes before its final version), then the
/// number of the beta.
fn parts(v: &str) -> Option<([u32; 3], bool, u32)> {
    let v = v.trim().trim_start_matches(['v', 'V']);
    let (numbers, beta) = v.split_once('-').map_or((v, None), |(n, b)| (n, Some(b)));
    let mut out = [0; 3];
    for (i, n) in numbers.split('.').enumerate() {
        *out.get_mut(i)? = n.parse().ok()?;
    }
    let which = beta.and_then(|b| b.rsplit('.').next()?.parse().ok()).unwrap_or(0);
    Some((out, beta.is_none(), which))
}

#[cfg(test)]
mod tests {
    use super::is_newer;

    #[test]
    fn compares_like_people_do() {
        for (new, old) in [("3.0.1", "3.0.0"), ("3.10", "3.9.9"), ("v3.0.0", "3.0.0-beta.4"), ("3.0.0-beta.10", "3.0.0-beta.9"), ("3.0.0-beta.1", "2.1.8")] {
            assert!(is_newer(new, old), "{new} > {old}");
            assert!(!is_newer(old, new), "{old} < {new}");
        }
        for same in ["3.0.0", "", "soon", "3.0.0.0.0", "3.x"] {
            assert!(!is_newer(same, "3.0.0"), "{same}");
        }
    }
}
