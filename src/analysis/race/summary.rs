//! What a project function does to locks on behalf of its caller: a
//! wrapper like `lock_table()` returns holding `table_mutex` on every path,
//! and `unlock_table()` returns with it released. A call to such a function
//! takes or drops those locks at the call site. A lock the wrapper is
//! given (`take(&a)` with `pthread_mutex_lock(m)` inside) is the caller's
//! argument.
//!
//! Summaries come from a walk of every function before the real one, so a
//! wrapper of a wrapper isn't followed. They count only as protection, never
//! as lock misuse: the wrapper's own name says nothing about its contract.

use std::collections::HashMap;

use super::ident::normalize;

/// A lock a summary names: a fixed one, or one reached through a
/// parameter (`m`, `q->lock`, `locks[i]` with `q`/`locks` a parameter).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum LockRef {
    Fixed(String),
    Param { index: usize, rest: String },
}

impl LockRef {
    /// `lock` (normalised) as named by a function whose parameters are
    /// `params`, in order (`None` for an unnamed one).
    fn of(lock: String, params: &[Option<String>]) -> LockRef {
        let param = params.iter().enumerate().find_map(|(index, param)| {
            let rest = lock.strip_prefix(param.as_deref()?)?;
            let continues = rest.is_empty() || ["->", ".", "["].iter().any(|s| rest.starts_with(s));
            continues.then(|| (index, rest.to_string()))
        });
        match param {
            Some((index, rest)) => LockRef::Param { index, rest },
            None => LockRef::Fixed(lock),
        }
    }

    /// The lock at a call with these argument texts.
    pub fn at_call(&self, args: &[String]) -> Option<String> {
        match self {
            LockRef::Fixed(lock) => Some(lock.clone()),
            LockRef::Param { index, rest } => {
                let arg = normalize(args.get(*index)?);
                (!arg.is_empty()).then(|| format!("{arg}{rest}"))
            }
        }
    }
}

/// The locks a function returns holding, and those it returns having
/// released, on every path.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct LockSummary {
    pub releases: Vec<LockRef>,
    pub acquires: Vec<LockRef>,
}

impl LockSummary {
    /// A summary from the locks (normalised) a function's exits all hold
    /// (`taken`) and all released (`dropped`), if it has any effect.
    pub fn of(params: &[Option<String>], taken: Vec<String>, dropped: Vec<String>) -> Option<Self> {
        if taken.is_empty() && dropped.is_empty() {
            return None;
        }
        let refs = |locks: Vec<String>| {
            locks
                .into_iter()
                .map(|lock| LockRef::of(lock, params))
                .collect()
        };
        Some(LockSummary {
            releases: refs(dropped),
            acquires: refs(taken),
        })
    }
}

/// Every function's summary, by bare name.
#[derive(Debug, Default)]
pub(super) struct Summaries {
    by_name: HashMap<String, Vec<(String, LockSummary)>>,
}

impl Summaries {
    pub fn add(&mut self, file: &str, name: &str, summary: LockSummary) {
        self.by_name
            .entry(name.to_string())
            .or_default()
            .push((file.to_string(), summary));
    }

    /// The summary of the function a call from `file` to `name` reaches:
    /// the one defined in the same file, or else the only one there is.
    /// Same-named definitions that disagree (two classes' `acquire`) name
    /// none: the call can't say which it means.
    pub fn get(&self, file: &str, name: &str) -> Option<&LockSummary> {
        let defined = self.by_name.get(name)?;
        let in_file: Vec<&LockSummary> = defined
            .iter()
            .filter(|(at, _)| at == file)
            .map(|(_, summary)| summary)
            .collect();
        let candidates = if in_file.is_empty() {
            defined.iter().map(|(_, summary)| summary).collect()
        } else {
            in_file
        };
        let (first, others) = candidates.split_first()?;
        others.iter().all(|other| other == first).then_some(*first)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(names: &[&str]) -> Vec<Option<String>> {
        names
            .iter()
            .map(|n| (!n.is_empty()).then(|| n.to_string()))
            .collect()
    }

    #[test]
    fn locks_reached_through_a_parameter_take_the_callers_argument() {
        let p = params(&["", "q"]);
        let args = ["1".to_string(), "&queue".to_string()];
        let at = |lock: &str| LockRef::of(lock.to_string(), &p).at_call(&args);
        assert_eq!(at("q").as_deref(), Some("queue"));
        assert_eq!(at("q->lock").as_deref(), Some("queue->lock"));
        assert_eq!(at("q[1]").as_deref(), Some("queue[1]"));
        assert_eq!(at("qlock").as_deref(), Some("qlock"));
        assert_eq!(at("table_mutex").as_deref(), Some("table_mutex"));
    }

    #[test]
    fn a_missing_argument_names_no_lock() {
        let lock = LockRef::of("m".to_string(), &params(&["m"]));
        assert_eq!(lock.at_call(&[]), None);
    }

    #[test]
    fn a_function_with_no_lock_effect_has_no_summary() {
        assert_eq!(LockSummary::of(&[], Vec::new(), Vec::new()), None);
    }

    #[test]
    fn the_same_files_definition_wins_and_others_must_be_unique() {
        let fixed = |lock: &str| LockSummary {
            releases: Vec::new(),
            acquires: vec![LockRef::Fixed(lock.to_string())],
        };
        let mut all = Summaries::default();
        all.add("a.c", "lock_it", fixed("a"));
        all.add("b.c", "lock_it", fixed("b"));
        all.add("b.c", "lock_one", fixed("one"));
        assert_eq!(all.get("b.c", "lock_it"), Some(&fixed("b")));
        assert_eq!(all.get("c.c", "lock_it"), None);
        assert_eq!(all.get("c.c", "lock_one"), Some(&fixed("one")));
        assert_eq!(all.get("c.c", "missing"), None);
    }

    #[test]
    fn same_named_wrappers_in_one_file_that_disagree_name_no_lock() {
        let fixed = |lock: &str| LockSummary {
            releases: Vec::new(),
            acquires: vec![LockRef::Fixed(lock.to_string())],
        };
        let mut all = Summaries::default();
        all.add("a.cc", "acquire", fixed("table"));
        all.add("a.cc", "acquire", fixed("queue"));
        all.add("a.cc", "enter", fixed("big"));
        all.add("a.cc", "enter", fixed("big"));
        assert_eq!(all.get("a.cc", "acquire"), None);
        assert_eq!(all.get("a.cc", "enter"), Some(&fixed("big")));
    }
}
