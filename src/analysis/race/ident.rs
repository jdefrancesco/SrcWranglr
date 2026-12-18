//! Normalising call-argument text so the same lock, routine, path or user
//! pointer compares equal however it is written: `&m`, `( &m )` and
//! `(pthread_mutex_t *)&m` are all `m`.

use super::names::bare;

/// `text` without whitespace, wrapping parentheses, casts or a leading `&`.
pub(super) fn normalize(text: &str) -> String {
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    strip(&compact).to_string()
}

fn strip(mut text: &str) -> &str {
    loop {
        let before = text;
        if let Some(rest) = text.strip_prefix('&') {
            text = rest;
        }
        if let Some(close) = matching_paren(text) {
            text = if close + 1 == text.len() {
                // `(m)`: the whole thing is parenthesised.
                &text[1..close]
            } else {
                // `(T *)m`: a cast.
                &text[close + 1..]
            };
        }
        if text == before {
            return text;
        }
    }
}

/// The index of the `)` closing a leading `(`, if `text` starts with one.
fn matching_paren(text: &str) -> Option<usize> {
    if !text.starts_with('(') {
        return None;
    }
    let mut depth = 0usize;
    for (index, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

/// The key two lock identities are compared by when judging protection.
/// A lock reached through a struct (`d->lock`, `&s.mtx`) is keyed by its
/// field name, since the same lock is often reached through differently
/// named pointers; an element of a lock array by the array.
pub(super) fn lock_key(id: &str) -> String {
    let id = without_subscripts(id);
    if id.contains("->") || id.contains('.') {
        let field = id.rsplit(['>', '.']).next().unwrap_or(&id);
        return format!(".{field}");
    }
    id
}

/// `text` with what each `[...]` holds dropped: `locks[it->id]` → `locks[]`.
fn without_subscripts(text: &str) -> String {
    let mut depth = 0usize;
    text.chars()
        .filter(|&c| {
            let keep = depth == 0 || c == ']' && depth == 1;
            match c {
                '[' => depth += 1,
                ']' => depth = depth.saturating_sub(1),
                _ => {}
            }
            keep
        })
        .collect()
}

/// The variable a lock identity is reached through: `cur->l` → `cur`,
/// `locks[i]` → `locks`, `m` → `m`.
pub(super) fn root_of(lock: &str) -> &str {
    let end = lock
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(lock.len());
    &lock[..end]
}

/// The function an argument names (`worker`, `&worker`, `(void *(*)(void *))worker`,
/// `&Server::run`), if it is a plain name.
pub(super) fn routine(argument: &str) -> Option<String> {
    let name = normalize(argument);
    let plain = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ':' || c == '~')
        && !name.starts_with(|c: char| c.is_ascii_digit());
    plain.then(|| bare(&name).to_string())
}

/// Whether two user-pointer arguments read overlapping user memory: the
/// same pointer, or a whole struct and one of its fields (`uarg` and
/// `&uarg->len`).
pub(super) fn same_user_memory(a: &str, b: &str) -> bool {
    let (a, b) = (normalize(a), normalize(b));
    a == b || base_of(&a) == Some(b.as_str()) || base_of(&b) == Some(a.as_str())
}

/// The pointer a field access goes through: `uarg->len` → `uarg`.
fn base_of(text: &str) -> Option<&str> {
    text.split_once("->").map(|(base, _)| base)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spellings_of_the_same_argument_normalise_alike() {
        assert_eq!(normalize("&m"), "m");
        assert_eq!(normalize("( & m )"), "m");
        assert_eq!(normalize("(pthread_mutex_t *)&m"), "m");
        assert_eq!(normalize("&d->lock"), "d->lock");
        assert_eq!(normalize("(void __user *)arg"), "arg");
    }

    #[test]
    fn struct_locks_are_keyed_by_field() {
        assert_eq!(lock_key("d->lock"), ".lock");
        assert_eq!(lock_key("dev->priv.lock"), ".lock");
        assert_eq!(lock_key("locks[i]"), "locks[]");
        assert_eq!(lock_key("lru_locks[it->slabs_clsid]"), "lru_locks[]");
        assert_eq!(lock_key("dev->locks[i.j]"), ".locks[]");
        assert_eq!(lock_key("m"), "m");
    }

    #[test]
    fn a_lock_is_rooted_at_the_variable_it_is_reached_through() {
        assert_eq!(root_of("cur->l"), "cur");
        assert_eq!(root_of("s.mtx"), "s");
        assert_eq!(root_of("locks[i]"), "locks");
        assert_eq!(root_of("m"), "m");
        assert_eq!(root_of("*p"), "");
    }

    #[test]
    fn routines_are_plain_names_however_cast() {
        assert_eq!(routine("worker").as_deref(), Some("worker"));
        assert_eq!(
            routine("(void *(*)(void *))worker").as_deref(),
            Some("worker")
        );
        assert_eq!(routine("&Server::run").as_deref(), Some("run"));
        assert_eq!(routine("SIG_IGN").as_deref(), Some("SIG_IGN"));
        assert_eq!(routine("handlers[i]"), None);
        assert_eq!(routine("0"), None);
    }

    #[test]
    fn a_struct_and_its_field_are_the_same_user_memory() {
        assert!(same_user_memory("arg", "arg"));
        assert!(same_user_memory("&uarg->len", "uarg"));
        assert!(!same_user_memory("&uarg->len", "&uarg->flags"));
        assert!(!same_user_memory("a", "b"));
    }
}
