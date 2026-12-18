//! Shared-data races and lock misuse, end to end through `findings`.

use super::findings;
use super::test_support::{found, lines};
use crate::analysis::Severity;
use crate::index::graph_of_files;

#[test]
fn an_unlocked_counter_shared_with_a_worker_is_a_race() {
    let source = lines(&[
        "int counter;",
        "void *worker(void *arg) {",
        "    counter++;",
        "    return 0;",
        "}",
        "int main(void) {",
        "    pthread_t t;",
        "    pthread_create(&t, 0, worker, 0);",
        "    printf(\"%d\\n\", counter);",
        "    pthread_join(t, 0);",
        "    return 0;",
        "}",
    ]);
    assert_eq!(found(&source), [("data-race".to_string(), 3)]);
}

#[test]
fn the_race_finding_names_both_sides() {
    let source = lines(&[
        "int counter;",
        "void *worker(void *arg) { counter++; return 0; }",
        "int main(void) {",
        "    pthread_t t;",
        "    pthread_create(&t, 0, worker, 0);",
        "    return counter;",
        "}",
    ]);
    let all = findings(&graph_of_files(&[("a.c", source.as_str())]));
    let race = all.iter().find(|f| f.rule == "data-race").expect("race");
    assert!(race.message.contains("`counter`"), "{}", race.message);
    assert!(race.message.contains("`worker`"), "{}", race.message);
    assert!(race.message.contains("a.c:6"), "{}", race.message);
    assert_eq!(race.cwe, Some(362));
    assert_eq!(race.tool, super::TOOL);
}

#[test]
fn both_sides_holding_the_same_mutex_is_not_a_race() {
    let source = lines(&[
        "pthread_mutex_t m;",
        "int counter;",
        "void *worker(void *arg) {",
        "    pthread_mutex_lock(&m);",
        "    counter++;",
        "    pthread_mutex_unlock(&m);",
        "    return 0;",
        "}",
        "int main(void) {",
        "    pthread_t t;",
        "    pthread_create(&t, 0, worker, 0);",
        "    pthread_mutex_lock(&m);",
        "    int seen = counter;",
        "    pthread_mutex_unlock(&m);",
        "    return seen;",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn a_lock_held_by_the_caller_protects_the_callee() {
    let source = lines(&[
        "pthread_mutex_t m;",
        "int counter;",
        "static void bump(void) { counter++; }",
        "void *worker(void *arg) {",
        "    pthread_mutex_lock(&m);",
        "    bump();",
        "    pthread_mutex_unlock(&m);",
        "    return 0;",
        "}",
        "int main(void) {",
        "    pthread_t t;",
        "    pthread_create(&t, 0, worker, 0);",
        "    pthread_mutex_lock(&m);",
        "    int seen = counter;",
        "    pthread_mutex_unlock(&m);",
        "    return seen;",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn different_locks_on_each_side_do_not_protect() {
    let source = lines(&[
        "pthread_mutex_t a, b;",
        "int counter;",
        "void *worker(void *arg) {",
        "    pthread_mutex_lock(&a);",
        "    counter++;",
        "    pthread_mutex_unlock(&a);",
        "    return 0;",
        "}",
        "int main(void) {",
        "    pthread_t t;",
        "    pthread_create(&t, 0, worker, 0);",
        "    pthread_mutex_lock(&b);",
        "    int seen = counter;",
        "    pthread_mutex_unlock(&b);",
        "    return seen;",
        "}",
    ]);
    assert_eq!(found(&source), [("data-race".to_string(), 5)]);
}

#[test]
fn different_fields_of_a_global_struct_do_not_race() {
    // cups' usb-darwin backend: one big `g` struct, each thread its own fields.
    let source = lines(&[
        "struct globals g;",
        "void *sidechannel(void *arg) {",
        "    g.drain_output = 1;",
        "    return 0;",
        "}",
        "int main(void) {",
        "    pthread_t t;",
        "    pthread_create(&t, 0, sidechannel, 0);",
        "    g.read_thread_stop = 0;",
        "    return 0;",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn the_same_field_of_a_global_struct_races_and_is_named() {
    let source = lines(&[
        "struct globals g;",
        "void *sidechannel(void *arg) {",
        "    g.drain_output = 1;",
        "    return 0;",
        "}",
        "int main(void) {",
        "    pthread_t t;",
        "    pthread_create(&t, 0, sidechannel, 0);",
        "    return g.drain_output;",
        "}",
    ]);
    let all = findings(&graph_of_files(&[("a.c", source.as_str())]));
    let rules: Vec<_> = all.iter().map(|f| (f.rule.as_str(), f.line)).collect();
    assert_eq!(rules, [("data-race", 3)]);
    assert!(
        all[0].message.contains("`g.drain_output`"),
        "{}",
        all[0].message
    );
}

#[test]
fn writes_before_the_thread_starts_are_not_a_race() {
    let source = lines(&[
        "int limit;",
        "void *worker(void *arg) { return (void *)(long)limit; }",
        "int main(void) {",
        "    pthread_t t;",
        "    limit = 5;",
        "    pthread_create(&t, 0, worker, 0);",
        "    pthread_join(t, 0);",
        "    return 0;",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn workers_started_in_a_loop_race_with_each_other() {
    let source = lines(&[
        "int counter;",
        "void *worker(void *arg) {",
        "    counter++;",
        "    return 0;",
        "}",
        "int main(void) {",
        "    pthread_t t[4];",
        "    for (int i = 0; i < 4; i++)",
        "        pthread_create(&t[i], 0, worker, 0);",
        "    return 0;",
        "}",
    ]);
    let all = findings(&graph_of_files(&[("a.c", source.as_str())]));
    let rules: Vec<_> = all.iter().map(|f| (f.rule.as_str(), f.line)).collect();
    assert_eq!(rules, [("data-race", 3)]);
    assert_eq!(all[0].severity, Severity::High, "two writers");
}

#[test]
fn a_single_worker_does_not_race_with_itself() {
    let source = lines(&[
        "int counter;",
        "void *worker(void *arg) { counter++; return 0; }",
        "int main(void) {",
        "    pthread_t t;",
        "    pthread_create(&t, 0, worker, 0);",
        "    pthread_join(t, 0);",
        "    return 0;",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn a_local_named_like_the_global_is_not_shared() {
    let source = lines(&[
        "int counter;",
        "void *worker(void *arg) {",
        "    int counter = 0;",
        "    counter++;",
        "    return 0;",
        "}",
        "int main(void) {",
        "    pthread_t t;",
        "    pthread_create(&t, 0, worker, 0);",
        "    return counter;",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn atomics_and_constants_are_not_shared_data() {
    let source = lines(&[
        "_Atomic int hits;",
        "const int limit = 3;",
        "void *worker(void *arg) { hits++; return (void *)(long)limit; }",
        "int main(void) {",
        "    pthread_t t;",
        "    pthread_create(&t, 0, worker, 0);",
        "    return hits + limit;",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn code_after_the_starting_call_returns_runs_alongside_the_thread() {
    let source = lines(&[
        "int state;",
        "void *worker(void *arg) { return (void *)(long)state; }",
        "static void start(void) {",
        "    pthread_t t;",
        "    pthread_create(&t, 0, worker, 0);",
        "}",
        "static void run(void) { state = 1; }",
        "int main(void) {",
        "    start();",
        "    run();",
        "    return 0;",
        "}",
    ]);
    assert_eq!(found(&source), [("data-race".to_string(), 7)]);
}

#[test]
fn a_cpp_lock_guard_protects_its_scope() {
    let source = lines(&[
        "std::mutex m;",
        "int counter;",
        "void worker() {",
        "    std::lock_guard<std::mutex> g(m);",
        "    counter++;",
        "}",
        "int main() {",
        "    std::thread t(worker);",
        "    {",
        "        std::lock_guard<std::mutex> g(m);",
        "        counter = 0;",
        "    }",
        "    t.join();",
        "    return 0;",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn a_std_thread_without_the_lock_races() {
    let source = lines(&[
        "std::mutex m;",
        "int counter;",
        "void worker() {",
        "    std::lock_guard<std::mutex> g(m);",
        "    counter++;",
        "}",
        "int main() {",
        "    std::thread t(worker);",
        "    counter = 0;",
        "    t.join();",
        "    return 0;",
        "}",
    ]);
    assert_eq!(found(&source), [("data-race".to_string(), 5)]);
}

#[test]
fn a_kernel_thread_under_a_spinlock_is_protected() {
    let source = lines(&[
        "static DEFINE_SPINLOCK(lock);",
        "static int pending;",
        "static int poller(void *data) {",
        "    spin_lock(&lock);",
        "    pending = 0;",
        "    spin_unlock(&lock);",
        "    return 0;",
        "}",
        "static int start(void) {",
        "    kthread_run(poller, NULL, \"poller\");",
        "    spin_lock(&lock);",
        "    pending++;",
        "    spin_unlock(&lock);",
        "    return 0;",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn a_lock_still_held_on_an_error_return_is_reported() {
    let source = lines(&[
        "int f(int x) {",
        "    pthread_mutex_lock(&m);",
        "    if (x < 0)",
        "        return -1;",
        "    pthread_mutex_unlock(&m);",
        "    return 0;",
        "}",
    ]);
    assert_eq!(found(&source), [("lock-not-released".to_string(), 4)]);
}

#[test]
fn unlocking_before_every_return_is_fine() {
    let source = lines(&[
        "int f(int x) {",
        "    pthread_mutex_lock(&m);",
        "    if (x < 0) {",
        "        pthread_mutex_unlock(&m);",
        "        return -1;",
        "    }",
        "    pthread_mutex_unlock(&m);",
        "    return 0;",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn dropping_the_callers_lock_around_a_wait_and_retaking_it_is_fine() {
    // avahi's poll callbacks: entered holding the lock, they release it
    // around poll() and take it back before returning.
    let source = lines(&[
        "static int poll_func(struct pollfd *ufds, int n, int timeout, void *data) {",
        "    pthread_mutex_unlock(&self->mutex);",
        "    int r = poll(ufds, n, timeout);",
        "    pthread_mutex_lock(&self->mutex);",
        "    return r;",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn returning_without_retaking_the_callers_lock_is_reported() {
    let source = lines(&[
        "static int poll_func(struct pollfd *ufds, int n, int timeout, void *data) {",
        "    pthread_mutex_unlock(&self->mutex);",
        "    int r = poll(ufds, n, timeout);",
        "    if (r < 0)",
        "        return r;",
        "    pthread_mutex_lock(&self->mutex);",
        "    return r;",
        "}",
    ]);
    assert_eq!(found(&source), [("lock-not-reacquired".to_string(), 5)]);
}

#[test]
fn a_lock_wrapper_that_returns_locked_is_not_reported() {
    let source = lines(&["void take(void) {", "    pthread_mutex_lock(&m);", "}"]);
    assert_eq!(found(&source), []);
}

#[test]
fn returning_early_when_the_lock_failed_is_fine() {
    let source = lines(&[
        "int f(void) {",
        "    if (pthread_mutex_lock(&m) != 0)",
        "        return -1;",
        "    work();",
        "    pthread_mutex_unlock(&m);",
        "    return 0;",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn an_interrupted_kernel_lock_checked_through_a_variable_is_fine() {
    let source = lines(&[
        "static int f(struct dev *d) {",
        "    int ret = mutex_lock_interruptible(&d->lock);",
        "    if (ret)",
        "        return ret;",
        "    d->count++;",
        "    mutex_unlock(&d->lock);",
        "    return 0;",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn a_failed_kernel_trylock_returning_early_is_fine() {
    let source = lines(&[
        "static int f(struct dev *d) {",
        "    if (!mutex_trylock(&d->lock))",
        "        return -EBUSY;",
        "    d->count++;",
        "    mutex_unlock(&d->lock);",
        "    return 0;",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn a_goto_to_the_unlocking_cleanup_is_fine() {
    let source = lines(&[
        "int f(int x) {",
        "    int ret = 0;",
        "    pthread_mutex_lock(&m);",
        "    if (x < 0) {",
        "        ret = -1;",
        "        goto out;",
        "    }",
        "    work();",
        "out:",
        "    pthread_mutex_unlock(&m);",
        "    return ret;",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn falling_off_the_end_while_locked_is_reported_at_the_end() {
    let source = lines(&[
        "void f(int x) {",
        "    pthread_mutex_lock(&m);",
        "    if (x) {",
        "        pthread_mutex_unlock(&m);",
        "        return;",
        "    }",
        "}",
    ]);
    assert_eq!(found(&source), [("lock-not-released".to_string(), 7)]);
}

#[test]
fn a_scoped_guard_is_released_by_its_scope() {
    let source = lines(&[
        "int f(int x) {",
        "    std::lock_guard<std::mutex> g(m);",
        "    if (x < 0)",
        "        return -1;",
        "    work();",
        "    return 0;",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn locking_twice_is_a_double_lock() {
    let source = lines(&[
        "void f(void) {",
        "    pthread_mutex_lock(&m);",
        "    pthread_mutex_lock(&m);",
        "    pthread_mutex_unlock(&m);",
        "}",
    ]);
    assert_eq!(found(&source), [("double-lock".to_string(), 3)]);
}

#[test]
fn read_locks_may_nest() {
    let source = lines(&[
        "void f(void) {",
        "    pthread_rwlock_rdlock(&rw);",
        "    pthread_rwlock_rdlock(&rw);",
        "    pthread_rwlock_unlock(&rw);",
        "    pthread_rwlock_unlock(&rw);",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn unlocking_twice_is_a_double_unlock() {
    let source = lines(&[
        "void f(void) {",
        "    spin_lock(&l);",
        "    spin_unlock(&l);",
        "    spin_unlock(&l);",
        "}",
    ]);
    assert_eq!(found(&source), [("double-unlock".to_string(), 4)]);
}

#[test]
fn opposite_lock_orders_are_an_inversion() {
    let source = lines(&[
        "void f(void) {",
        "    pthread_mutex_lock(&a);",
        "    pthread_mutex_lock(&b);",
        "    pthread_mutex_unlock(&b);",
        "    pthread_mutex_unlock(&a);",
        "}",
        "void g(void) {",
        "    pthread_mutex_lock(&b);",
        "    pthread_mutex_lock(&a);",
        "    pthread_mutex_unlock(&a);",
        "    pthread_mutex_unlock(&b);",
        "}",
    ]);
    assert_eq!(found(&source), [("lock-order-inversion".to_string(), 9)]);
}

#[test]
fn the_same_lock_order_everywhere_is_fine() {
    let source = lines(&[
        "void f(void) {",
        "    pthread_mutex_lock(&a);",
        "    pthread_mutex_lock(&b);",
        "    pthread_mutex_unlock(&b);",
        "    pthread_mutex_unlock(&a);",
        "}",
        "void g(void) {",
        "    pthread_mutex_lock(&a);",
        "    pthread_mutex_lock(&b);",
        "    pthread_mutex_unlock(&b);",
        "    pthread_mutex_unlock(&a);",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn a_project_lock_wrapper_protects_its_callers() {
    let source = lines(&[
        "pthread_mutex_t table_mutex;",
        "int count;",
        "static void lock_table(void) { pthread_mutex_lock(&table_mutex); }",
        "static void unlock_table(void) { pthread_mutex_unlock(&table_mutex); }",
        "void *worker(void *arg) {",
        "    lock_table();",
        "    count++;",
        "    unlock_table();",
        "    return 0;",
        "}",
        "int main(void) {",
        "    pthread_t t;",
        "    pthread_create(&t, 0, worker, 0);",
        "    lock_table();",
        "    count++;",
        "    unlock_table();",
        "    pthread_join(t, 0);",
        "    return 0;",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

/// Both sides take a lock through `take(&lock)`, a wrapper given the lock.
fn through_a_wrapper_taking(main_lock: &str) -> String {
    lines(&[
        "pthread_mutex_t a, b;",
        "int count;",
        "void take(int n, pthread_mutex_t *m) { pthread_mutex_lock(m); }",
        "void give(pthread_mutex_t *m) { pthread_mutex_unlock(m); }",
        "void *worker(void *arg) {",
        "    take(1, &a);",
        "    count++;",
        "    give(&a);",
        "    return 0;",
        "}",
        "int main(void) {",
        "    pthread_t t;",
        "    pthread_create(&t, 0, worker, 0);",
        &format!("    take(1, &{main_lock});"),
        "    count++;",
        &format!("    give(&{main_lock});"),
        "    pthread_join(t, 0);",
        "    return 0;",
        "}",
    ])
}

#[test]
fn a_wrapper_given_the_lock_protects_by_that_lock() {
    assert_eq!(found(&through_a_wrapper_taking("a")), []);
}

#[test]
fn a_wrapper_given_different_locks_does_not_protect() {
    assert_eq!(
        found(&through_a_wrapper_taking("b")),
        [("data-race".to_string(), 7)]
    );
}

#[test]
fn unlocking_at_a_goto_label_on_the_error_path_is_fine() {
    let source = lines(&[
        "int f(int err) {",
        "    pthread_mutex_lock(&m);",
        "    if (err)",
        "        goto out_unlock;",
        "    work();",
        "    pthread_mutex_unlock(&m);",
        "    return 0;",
        "out_unlock:",
        "    pthread_mutex_unlock(&m);",
        "    return -1;",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn a_lock_still_held_when_a_goto_reaches_the_return_is_reported() {
    let source = lines(&[
        "int f(int err) {",
        "    int ret = 0;",
        "    pthread_mutex_lock(&m);",
        "    if (err) {",
        "        ret = -1;",
        "        goto out;",
        "    }",
        "    pthread_mutex_unlock(&m);",
        "    return 0;",
        "out:",
        "    return ret;",
        "}",
    ]);
    assert_eq!(found(&source), [("lock-not-released".to_string(), 11)]);
}

#[test]
fn a_guard_in_a_range_for_is_released_each_time_round() {
    let source = lines(&[
        "void f(std::vector<int> &v) {",
        "    for (auto &x : v) {",
        "        std::lock_guard<std::mutex> g(m);",
        "        x++;",
        "    }",
        "    std::lock_guard<std::mutex> again(m);",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn an_early_return_in_a_try_block_is_a_path_of_its_own() {
    let source = lines(&[
        "int f(int err) {",
        "    pthread_mutex_lock(&m);",
        "    try {",
        "        if (err) {",
        "            pthread_mutex_unlock(&m);",
        "            return -1;",
        "        }",
        "        work();",
        "    } catch (...) {",
        "        recover();",
        "    }",
        "    pthread_mutex_unlock(&m);",
        "    return 0;",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

/// `int f(int a) { return (a + (a + … a)); }`, `depth` parentheses deep.
fn nested(depth: usize) -> String {
    format!(
        "int g;\nint f(int a) {{ g = 1; return {}a{}; }}\n",
        "(a + ".repeat(depth),
        ")".repeat(depth)
    )
}

#[test]
fn a_function_nested_thousands_deep_is_skipped_without_overflowing() {
    assert_eq!(found(&nested(3_000)), []);
}

#[test]
fn a_function_nested_just_under_the_limit_is_still_walked() {
    let source = nested(140)
        + &lines(&[
            "void *w(void *x) { g++; return 0; }",
            "int main(void) {",
            "    pthread_t t;",
            "    pthread_create(&t, 0, w, 0);",
            "    return f(0);",
            "}",
        ]);
    assert_eq!(found(&source), [("data-race".to_string(), 3)]);
}

#[test]
fn a_comment_among_the_arguments_does_not_shift_them() {
    let source = lines(&[
        "pthread_mutex_t a;",
        "int count;",
        "void take(int n, pthread_mutex_t *m) { pthread_mutex_lock(m); }",
        "void give(pthread_mutex_t *m) { pthread_mutex_unlock(m); }",
        "void *worker(void *arg) {",
        "    take(/* how many */ 1, &a);",
        "    count++;",
        "    give(&a);",
        "    return 0;",
        "}",
        "int main(void) {",
        "    pthread_t t;",
        "    pthread_create(&t, 0, worker, 0);",
        "    take(1, &a);",
        "    count++;",
        "    give(&a);",
        "    pthread_join(t, 0);",
        "    return 0;",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn relocking_a_unique_lock_keeps_it_scoped() {
    let source = lines(&[
        "void f(int x) {",
        "    std::unique_lock<std::mutex> lk(m);",
        "    if (x)",
        "        return;",
        "    lk.unlock();",
        "    work();",
        "    lk.lock();",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn hand_over_hand_locking_down_a_list_is_not_a_double_lock() {
    let source = lines(&[
        "void walk(struct node *cur) {",
        "    struct node *prev;",
        "    pthread_mutex_lock(&cur->l);",
        "    while (cur->next) {",
        "        prev = cur;",
        "        cur = cur->next;",
        "        pthread_mutex_lock(&cur->l);",
        "        pthread_mutex_unlock(&prev->l);",
        "    }",
        "    pthread_mutex_unlock(&cur->l);",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn locking_the_same_place_twice_without_moving_is_still_a_double_lock() {
    let source = lines(&[
        "void f(struct node *cur) {",
        "    pthread_mutex_lock(&cur->l);",
        "    pthread_mutex_lock(&cur->l);",
        "}",
    ]);
    assert_eq!(found(&source), [("double-lock".to_string(), 3)]);
}

#[test]
fn locking_two_objects_in_address_order_is_not_an_inversion() {
    let source = lines(&[
        "void transfer(struct acct *a, struct acct *b) {",
        "    if (a < b) {",
        "        pthread_mutex_lock(&a->m);",
        "        pthread_mutex_lock(&b->m);",
        "    } else {",
        "        pthread_mutex_lock(&b->m);",
        "        pthread_mutex_lock(&a->m);",
        "    }",
        "    move(a, b);",
        "    pthread_mutex_unlock(&a->m);",
        "    pthread_mutex_unlock(&b->m);",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn a_recursive_glib_mutex_may_be_taken_again() {
    let source = lines(&[
        "void f(void) {",
        "    g_rec_mutex_lock(&m);",
        "    g_rec_mutex_lock(&m);",
        "    g_rec_mutex_unlock(&m);",
        "    g_rec_mutex_unlock(&m);",
        "}",
    ]);
    assert_eq!(found(&source), []);
}
