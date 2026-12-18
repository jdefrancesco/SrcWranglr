//! The calls the race checks key off, by name: lock primitives (and names
//! that merely look like locks), thread starters, signal installers,
//! async-signal-unsafe functions, and the check/use and user-fetch calls
//! behind TOCTOU and double-fetch.

/// How a lock call's return value says it took the lock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Success {
    /// It always takes the lock (returns void, or its result is ignored).
    Always,
    /// It took the lock when it returned 0 (`pthread_mutex_trylock`,
    /// `mutex_lock_interruptible`).
    Zero,
    /// It took the lock when it returned non-zero (the kernel's
    /// `mutex_trylock`/`spin_trylock`, `TryEnterCriticalSection`).
    NonZero,
}

/// What a lock call does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LockOp {
    /// Takes the lock; `shared` is a reader lock, which may be taken again
    /// while held.
    Acquire {
        shared: bool,
        success: Success,
    },
    Release,
}

/// A recognised lock call: a known primitive, or a project name that looks
/// like one. Only known primitives are judged for misuse (a lock left held,
/// taken twice); look-alikes only count as protection for shared data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct LockCall {
    pub op: LockOp,
    pub known: bool,
}

const EXCLUSIVE: LockOp = LockOp::Acquire {
    shared: false,
    success: Success::Always,
};
const EXCLUSIVE_ZERO: LockOp = LockOp::Acquire {
    shared: false,
    success: Success::Zero,
};
const EXCLUSIVE_NONZERO: LockOp = LockOp::Acquire {
    shared: false,
    success: Success::NonZero,
};
const SHARED: LockOp = LockOp::Acquire {
    shared: true,
    success: Success::Always,
};
const SHARED_ZERO: LockOp = LockOp::Acquire {
    shared: true,
    success: Success::Zero,
};
const SHARED_NONZERO: LockOp = LockOp::Acquire {
    shared: true,
    success: Success::NonZero,
};
const RELEASE: LockOp = LockOp::Release;

/// Lock primitives called as functions, the lock being the first argument.
const PRIMITIVES: &[(&str, LockOp)] = &[
    // POSIX and C11: 0 on success.
    ("pthread_mutex_lock", EXCLUSIVE_ZERO),
    ("pthread_mutex_trylock", EXCLUSIVE_ZERO),
    ("pthread_mutex_timedlock", EXCLUSIVE_ZERO),
    ("pthread_mutex_unlock", RELEASE),
    ("pthread_spin_lock", EXCLUSIVE_ZERO),
    ("pthread_spin_trylock", EXCLUSIVE_ZERO),
    ("pthread_spin_unlock", RELEASE),
    ("pthread_rwlock_wrlock", EXCLUSIVE_ZERO),
    ("pthread_rwlock_trywrlock", EXCLUSIVE_ZERO),
    ("pthread_rwlock_timedwrlock", EXCLUSIVE_ZERO),
    ("pthread_rwlock_rdlock", SHARED_ZERO),
    ("pthread_rwlock_tryrdlock", SHARED_ZERO),
    ("pthread_rwlock_timedrdlock", SHARED_ZERO),
    ("pthread_rwlock_unlock", RELEASE),
    ("mtx_lock", EXCLUSIVE_ZERO),
    ("mtx_trylock", EXCLUSIVE_ZERO),
    ("mtx_timedlock", EXCLUSIVE_ZERO),
    ("mtx_unlock", RELEASE),
    // Windows.
    ("EnterCriticalSection", EXCLUSIVE),
    ("TryEnterCriticalSection", EXCLUSIVE_NONZERO),
    ("LeaveCriticalSection", RELEASE),
    ("AcquireSRWLockExclusive", EXCLUSIVE),
    ("TryAcquireSRWLockExclusive", EXCLUSIVE_NONZERO),
    ("ReleaseSRWLockExclusive", RELEASE),
    ("AcquireSRWLockShared", SHARED),
    ("TryAcquireSRWLockShared", SHARED_NONZERO),
    ("ReleaseSRWLockShared", RELEASE),
    // GLib and libuv.
    ("g_mutex_lock", EXCLUSIVE),
    ("g_mutex_trylock", EXCLUSIVE_NONZERO),
    ("g_mutex_unlock", RELEASE),
    ("g_rec_mutex_lock", SHARED),
    ("g_rec_mutex_unlock", RELEASE),
    ("g_rw_lock_writer_lock", EXCLUSIVE),
    ("g_rw_lock_writer_unlock", RELEASE),
    ("g_rw_lock_reader_lock", SHARED),
    ("g_rw_lock_reader_unlock", RELEASE),
    ("uv_mutex_lock", EXCLUSIVE),
    ("uv_mutex_trylock", EXCLUSIVE_ZERO),
    ("uv_mutex_unlock", RELEASE),
    ("uv_rwlock_wrlock", EXCLUSIVE),
    ("uv_rwlock_wrunlock", RELEASE),
    ("uv_rwlock_rdlock", SHARED),
    ("uv_rwlock_rdunlock", RELEASE),
    // Linux kernel: void locks, interruptible ones 0 on success, trylocks
    // non-zero on success.
    ("spin_lock", EXCLUSIVE),
    ("spin_lock_irq", EXCLUSIVE),
    ("spin_lock_irqsave", EXCLUSIVE),
    ("spin_lock_bh", EXCLUSIVE),
    ("spin_lock_nested", EXCLUSIVE),
    ("spin_trylock", EXCLUSIVE_NONZERO),
    ("spin_trylock_irq", EXCLUSIVE_NONZERO),
    ("spin_trylock_irqsave", EXCLUSIVE_NONZERO),
    ("spin_trylock_bh", EXCLUSIVE_NONZERO),
    ("spin_unlock", RELEASE),
    ("spin_unlock_irq", RELEASE),
    ("spin_unlock_irqrestore", RELEASE),
    ("spin_unlock_bh", RELEASE),
    ("raw_spin_lock", EXCLUSIVE),
    ("raw_spin_lock_irq", EXCLUSIVE),
    ("raw_spin_lock_irqsave", EXCLUSIVE),
    ("raw_spin_lock_bh", EXCLUSIVE),
    ("raw_spin_trylock", EXCLUSIVE_NONZERO),
    ("raw_spin_unlock", RELEASE),
    ("raw_spin_unlock_irq", RELEASE),
    ("raw_spin_unlock_irqrestore", RELEASE),
    ("raw_spin_unlock_bh", RELEASE),
    ("mutex_lock", EXCLUSIVE),
    ("mutex_lock_nested", EXCLUSIVE),
    ("mutex_lock_interruptible", EXCLUSIVE_ZERO),
    ("mutex_lock_killable", EXCLUSIVE_ZERO),
    ("mutex_trylock", EXCLUSIVE_NONZERO),
    ("mutex_unlock", RELEASE),
    ("read_lock", SHARED),
    ("read_lock_irq", SHARED),
    ("read_lock_irqsave", SHARED),
    ("read_lock_bh", SHARED),
    ("read_trylock", SHARED_NONZERO),
    ("read_unlock", RELEASE),
    ("read_unlock_irq", RELEASE),
    ("read_unlock_irqrestore", RELEASE),
    ("read_unlock_bh", RELEASE),
    ("write_lock", EXCLUSIVE),
    ("write_lock_irq", EXCLUSIVE),
    ("write_lock_irqsave", EXCLUSIVE),
    ("write_lock_bh", EXCLUSIVE),
    ("write_trylock", EXCLUSIVE_NONZERO),
    ("write_unlock", RELEASE),
    ("write_unlock_irq", RELEASE),
    ("write_unlock_irqrestore", RELEASE),
    ("write_unlock_bh", RELEASE),
    ("down_read", SHARED),
    ("down_read_killable", SHARED_ZERO),
    ("down_read_interruptible", SHARED_ZERO),
    ("down_read_trylock", SHARED_NONZERO),
    ("up_read", RELEASE),
    ("down_write", EXCLUSIVE),
    ("down_write_killable", EXCLUSIVE_ZERO),
    ("down_write_trylock", EXCLUSIVE_NONZERO),
    ("up_write", RELEASE),
];

/// `std::mutex`-style lock methods, the lock being the receiver.
const METHODS: &[(&str, LockOp)] = &[
    ("lock", EXCLUSIVE),
    ("try_lock", EXCLUSIVE_NONZERO),
    ("unlock", RELEASE),
    ("lock_shared", SHARED),
    ("try_lock_shared", SHARED_NONZERO),
    ("unlock_shared", RELEASE),
];

/// Names ending in "lock" that don't take one.
const NOT_LOCKS: &[&str] = &[
    "block", "clock", "flock", "unblock", "deadlock", "sigblock", "mlock", "munlock", "getlock",
    "setlock", "nolock", "no_lock",
];

/// A call to `name` as a plain function, if it takes or drops a lock.
pub(super) fn lock_call(name: &str) -> Option<LockCall> {
    let name = bare(name);
    if let Some((_, op)) = PRIMITIVES.iter().find(|(known, _)| *known == name) {
        return Some(LockCall {
            op: *op,
            known: true,
        });
    }
    look_alike(name).map(|op| LockCall { op, known: false })
}

/// A call to the method `name` on a lock object, if it takes or drops it.
pub(super) fn lock_method(name: &str) -> Option<LockCall> {
    METHODS
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, op)| LockCall {
            op: *op,
            known: true,
        })
}

/// Whether source text may call a known lock primitive or method: one of
/// their names is in it. Cheap enough to skip lock-free files with.
pub(super) fn may_take_locks(text: &str) -> bool {
    [
        "lock",
        "Lock",
        "LOCK",
        "CriticalSection",
        "down_read",
        "down_write",
        "up_read",
        "up_write",
    ]
    .iter()
    .any(|stem| text.contains(stem))
}

/// A project name that reads like a lock (`ast_mutex_lock`, `LOCK`,
/// `dev_unlock`). A try-lock look-alike is left out: whether it took the
/// lock depends on a return convention we can't know.
fn look_alike(name: &str) -> Option<LockOp> {
    let lower = name.to_ascii_lowercase();
    let not_a_lock = NOT_LOCKS.iter().any(|word| lower.ends_with(word))
        || lower.contains("trylock")
        || lower.contains("try_lock")
        || ["is", "has", "init", "assert", "lockdep", "check"]
            .iter()
            .any(|prefix| lower.starts_with(prefix));
    if not_a_lock {
        return None;
    }
    if lower.ends_with("unlock") {
        Some(RELEASE)
    } else if lower.ends_with("lock") {
        Some(EXCLUSIVE)
    } else {
        None
    }
}

/// The argument positions holding the routine a call starts running
/// concurrently: a thread's start routine, a work item, timer or interrupt
/// handler. `thread`/`jthread` are `std::thread` constructions.
pub(super) fn thread_start(name: &str) -> Option<&'static [usize]> {
    let positions: &'static [usize] = match bare(name) {
        "pthread_create" | "CreateThread" | "_beginthreadex" | "devm_request_irq" => &[2],
        "thrd_create" | "g_thread_new" | "g_thread_try_new" | "uv_thread_create" | "INIT_WORK"
        | "INIT_DELAYED_WORK" | "timer_setup" | "setup_timer" | "tasklet_init"
        | "tasklet_setup" | "request_irq" => &[1],
        "_beginthread"
        | "g_thread_create"
        | "kthread_run"
        | "kthread_create"
        | "kthread_create_on_node"
        | "kthread_create_on_cpu"
        | "kthread_run_on_cpu"
        | "thread"
        | "jthread" => &[0],
        "request_threaded_irq" => &[1, 2],
        "devm_request_threaded_irq" => &[2, 3],
        // `std::async(policy, f)` or `std::async(f)`.
        "async" => &[0, 1],
        _ => return None,
    };
    Some(positions)
}

/// Calls that wait for a started routine to finish (or cancel it), so code
/// after them no longer runs alongside it.
pub(super) fn waits_for_routine(name: &str) -> bool {
    matches!(
        bare(name),
        "pthread_join"
            | "thrd_join"
            | "g_thread_join"
            | "uv_thread_join"
            | "join"
            | "WaitForSingleObject"
            | "WaitForMultipleObjects"
            | "kthread_stop"
            | "kthread_stop_put"
            | "cancel_work_sync"
            | "cancel_delayed_work_sync"
            | "flush_work"
            | "flush_delayed_work"
            | "flush_workqueue"
            | "drain_workqueue"
            | "destroy_workqueue"
            | "del_timer_sync"
            | "timer_delete_sync"
            | "timer_shutdown_sync"
            | "tasklet_kill"
            | "free_irq"
            | "synchronize_irq"
    )
}

/// Calls installing a signal handler as their second argument.
pub(super) fn installs_handler(name: &str) -> bool {
    matches!(
        bare(name),
        "signal" | "sigset" | "bsd_signal" | "sysv_signal"
    )
}

/// The `struct sigaction` fields holding a handler.
pub(super) fn is_handler_field(field: &str) -> bool {
    matches!(field, "sa_handler" | "sa_sigaction")
}

/// Functions a signal handler must not call: they take locks or touch
/// state the interrupted code may be in the middle of changing (POSIX's
/// async-signal-safe list excludes them).
const SIGNAL_UNSAFE: &[&str] = &[
    // The heap.
    "malloc",
    "calloc",
    "realloc",
    "reallocarray",
    "free",
    "strdup",
    "strndup",
    "asprintf",
    "vasprintf", // Buffered stdio.
    "printf",
    "fprintf",
    "vprintf",
    "vfprintf",
    "sprintf",
    "snprintf",
    "vsprintf",
    "vsnprintf",
    "dprintf",
    "vdprintf",
    "puts",
    "fputs",
    "putchar",
    "fputc",
    "putc",
    "fwrite",
    "fread",
    "fflush",
    "fclose",
    "fopen",
    "fdopen",
    "freopen",
    "fgets",
    "fscanf",
    "scanf",
    "sscanf",
    "perror", // Logging and process exit.
    "syslog",
    "vsyslog",
    "openlog",
    "closelog",
    "exit",
    "atexit",
    // Static buffers and locale.
    "localtime",
    "gmtime",
    "ctime",
    "asctime",
    "mktime",
    "strftime",
    "strtok",
    "strerror",
    "setlocale",
    "getenv",
    "setenv",
    "putenv",
    "unsetenv",
    "getpwnam",
    "getpwuid",
    "getgrnam",
    "getgrgid",
    "gethostbyname",
    "gethostbyaddr",
    "getaddrinfo",
    "freeaddrinfo",
    // Loader, threads, subprocesses.
    "dlopen",
    "dlsym",
    "dlclose",
    "pthread_mutex_lock",
    "pthread_mutex_unlock",
    "pthread_cond_signal",
    "pthread_cond_broadcast",
    "pthread_cond_wait",
    "popen",
    "pclose",
    "system",
    "longjmp",
];

/// Whether a signal handler must not call `name`.
pub(super) fn is_signal_unsafe(name: &str) -> bool {
    SIGNAL_UNSAFE.contains(&bare(name))
}

/// Calls that check a file by path, and which argument is the path.
const PATH_CHECKS: &[(&str, usize)] = &[
    ("access", 0),
    ("faccessat", 1),
    ("eaccess", 0),
    ("euidaccess", 0),
    ("stat", 0),
    ("lstat", 0),
    ("stat64", 0),
    ("lstat64", 0),
    ("fstatat", 1),
    ("fstatat64", 1),
    ("statx", 1),
    ("_access", 0),
    ("_waccess", 0),
    ("_stat", 0),
    ("_wstat", 0),
    ("GetFileAttributes", 0),
    ("GetFileAttributesA", 0),
    ("GetFileAttributesW", 0),
    ("GetFileAttributesExA", 0),
    ("GetFileAttributesExW", 0),
    ("PathFileExists", 0),
    ("PathFileExistsA", 0),
    ("PathFileExistsW", 0),
];

/// Calls that act on a file by path and follow a symlink there, and which
/// arguments are paths. Left out: removing or renaming (`unlink`, `rename`,
/// `lchown` act on a symlink itself, so swapping one in redirects nothing),
/// and making a directory or FIFO found missing (it fails safely if
/// something appeared in between).
const PATH_USES: &[(&str, &[usize])] = &[
    ("open", &[0]),
    ("open64", &[0]),
    ("openat", &[1]),
    ("openat64", &[1]),
    ("creat", &[0]),
    ("fopen", &[0]),
    ("fopen64", &[0]),
    ("freopen", &[0]),
    ("chmod", &[0]),
    ("chown", &[0]),
    ("fchmodat", &[1]),
    ("fchownat", &[1]),
    ("truncate", &[0]),
    ("execv", &[0]),
    ("execve", &[0]),
    ("execvp", &[0]),
    ("execl", &[0]),
    ("execlp", &[0]),
    ("execle", &[0]),
    ("utime", &[0]),
    ("utimes", &[0]),
    ("_open", &[0]),
    ("_wopen", &[0]),
    ("_wfopen", &[0]),
    ("CreateFile", &[0]),
    ("CreateFileA", &[0]),
    ("CreateFileW", &[0]),
];

/// Calls that check an already-open file — re-checking after the open is
/// the safe pattern, so it clears a check-then-use.
const VERIFY_OPEN: &[&str] = &["fstat", "fstat64", "_fstat", "GetFileInformationByHandle"];

/// The path argument of a call that checks a file by path.
pub(super) fn path_check(name: &str) -> Option<usize> {
    let name = bare(name);
    PATH_CHECKS
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, arg)| *arg)
}

/// The path arguments of a call that acts on a file by path.
pub(super) fn path_use(name: &str) -> Option<&'static [usize]> {
    let name = bare(name);
    PATH_USES
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, args)| *args)
}

/// Whether a call re-checks an open file.
pub(super) fn verifies_open_file(name: &str) -> bool {
    VERIFY_OPEN.contains(&bare(name))
}

/// The user-pointer argument of a call copying memory in from userspace.
pub(super) fn user_fetch(name: &str) -> Option<usize> {
    match bare(name) {
        "copy_from_user"
        | "__copy_from_user"
        | "raw_copy_from_user"
        | "__copy_from_user_inatomic"
        | "get_user"
        | "__get_user" => Some(1),
        "memdup_user" | "vmemdup_user" | "memdup_user_nul" | "strndup_user" => Some(0),
        "copy_struct_from_user" => Some(2),
        _ => None,
    }
}

/// The call name without a namespace, e.g. `std::thread` → `thread`.
pub(super) fn bare(name: &str) -> &str {
    name.rsplit("::").next().unwrap_or(name).trim()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primitives_know_their_success_convention() {
        let posix = lock_call("pthread_mutex_trylock").expect("known");
        assert!(posix.known);
        assert_eq!(
            posix.op,
            LockOp::Acquire {
                shared: false,
                success: Success::Zero
            }
        );
        let kernel = lock_call("mutex_trylock").expect("known");
        assert_eq!(
            kernel.op,
            LockOp::Acquire {
                shared: false,
                success: Success::NonZero
            }
        );
        assert_eq!(
            lock_call("spin_unlock").map(|c| c.op),
            Some(LockOp::Release)
        );
    }

    #[test]
    fn lock_look_alikes_count_but_are_not_known() {
        let alike = lock_call("ast_mutex_lock").expect("look-alike");
        assert!(!alike.known);
        assert_eq!(lock_call("UNLOCK").map(|c| c.op), Some(LockOp::Release));
        assert_eq!(lock_call("clock"), None);
        assert_eq!(lock_call("flock"), None);
        assert_eq!(lock_call("my_trylock"), None);
        assert_eq!(lock_call("spin_lock_init"), None);
        assert_eq!(lock_call("is_locked"), None);
        assert_eq!(lock_call("do_item_unlink_nolock"), None);
    }

    #[test]
    fn thread_starters_name_the_routine_argument() {
        assert_eq!(thread_start("pthread_create"), Some(&[2][..]));
        assert_eq!(thread_start("std::thread"), Some(&[0][..]));
        assert_eq!(thread_start("kthread_run"), Some(&[0][..]));
        assert_eq!(thread_start("printf"), None);
    }

    #[test]
    fn signal_safety_and_file_calls_are_recognised() {
        assert!(is_signal_unsafe("malloc"));
        assert!(is_signal_unsafe("syslog"));
        assert!(!is_signal_unsafe("write"));
        assert!(!is_signal_unsafe("_exit"));
        assert_eq!(path_check("access"), Some(0));
        assert_eq!(path_use("fopen"), Some(&[0][..]));
        assert_eq!(path_use("unlink"), None, "doesn't follow a symlink");
        assert_eq!(path_use("mkdir"), None);
        assert_eq!(user_fetch("copy_from_user"), Some(1));
    }

    #[test]
    fn every_known_lock_name_passes_the_cheap_filter() {
        let names = PRIMITIVES
            .iter()
            .chain(METHODS.iter())
            .map(|(name, _)| *name);
        for name in names {
            assert!(may_take_locks(name), "{name}");
        }
        assert!(!may_take_locks("int f(void) { return g(); }"));
    }
}
