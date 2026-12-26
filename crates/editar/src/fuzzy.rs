fn is_inside(query: &str, text: &str) -> bool {
    if !query.is_ascii() || !text.is_ascii() {
        return true;
    }
    let mut left = text.bytes();
    query
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .all(|wanted| left.any(|byte| byte.eq_ignore_ascii_case(&wanted)))
}

pub fn score(query: &str, text: &str) -> Option<(i32, Vec<usize>)> {
    if query.is_empty() {
        return Some((0, Vec::new()));
    }
    if !is_inside(query, text) {
        return None;
    }
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let name = text.rfind('/').map_or(0, |ix| ix + 1);
    let forward = walk(query, &chars, 0)?;
    let tail = chars.iter().position(|(ix, _)| *ix >= name).unwrap_or(0);
    let best = walk(query, &chars, tail).unwrap_or(forward);
    let mut total = 0;
    let mut previous = None;
    for &at in &best {
        let (byte, c) = chars[at];
        total += 10;
        if previous.is_some_and(|last| last + 1 == at) {
            total += 16;
        }
        let before = at.checked_sub(1).map(|ix| chars[ix].1);
        if before.is_none_or(|b| !b.is_alphanumeric() || (b.is_lowercase() && c.is_uppercase())) {
            total += 12;
        }
        if byte >= name {
            total += 6;
        }
        previous = Some(at);
    }
    let first = best[0] as i32;
    total -= (first - tail as i32).clamp(0, 15) + chars.len() as i32 / 8;
    Some((total, best.into_iter().map(|at| chars[at].0).collect()))
}

fn walk(query: &str, chars: &[(usize, char)], from: usize) -> Option<Vec<usize>> {
    let same = |a: char, b: char| a == b || a.to_lowercase().eq(b.to_lowercase());
    let query: Vec<char> = query.chars().filter(|c| !c.is_whitespace()).collect();
    if let Some(start) = (from..(chars.len() + 1).saturating_sub(query.len())).find(|start| {
        query
            .iter()
            .enumerate()
            .all(|(ix, c)| same(*c, chars[start + ix].1))
    }) {
        return (!query.is_empty()).then(|| (start..start + query.len()).collect());
    }
    let mut out = Vec::with_capacity(query.len());
    let mut at = from;
    for c in &query {
        at += chars[at.min(chars.len())..]
            .iter()
            .position(|(_, other)| same(*c, *other))?;
        out.push(at);
        at += 1;
    }
    let mut end = *out.last()?;
    for (slot, c) in out.iter_mut().zip(&query).rev() {
        while !same(*c, chars[end].1) {
            end -= 1;
        }
        *slot = end;
        end = end.saturating_sub(1);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::score;

    #[test]
    fn ranks_file_names_first() {
        let points = |text| score("user", text).unwrap().0;
        assert!(points("app/Models/User.php") > points("users/app/config.php"));
        assert!(points("app/User.php") > points("app/Other/superuser.php"));
        assert!(score("xyz", "abc").is_none());
        assert_eq!(score("uc", "app/UserController.php").unwrap().1, [4, 8]);
        assert_eq!(score("é", "É").unwrap().1, [0]);
        assert!(score("abcd", "abc").is_none());
    }
}
