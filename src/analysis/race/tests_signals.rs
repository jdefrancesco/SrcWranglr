//! Signal-handler races and check-then-use (TOCTOU / double-fetch), end to
//! end through `findings`.

use super::findings;
use super::test_support::{found, lines};
use crate::analysis::Severity;
use crate::index::graph_of_files;

#[test]
fn heap_calls_in_a_signal_handler_are_unsafe() {
    let source = lines(&[
        "void on_alarm(int sig) {",
        "    char *p = malloc(8);",
        "    free(p);",
        "}",
        "int main(void) {",
        "    signal(SIGALRM, on_alarm);",
        "    pause();",
        "    return 0;",
        "}",
    ]);
    assert_eq!(
        found(&source),
        [
            ("signal-unsafe-call".to_string(), 2),
            ("signal-unsafe-call".to_string(), 3),
        ]
    );
}

#[test]
fn an_unsafe_call_in_the_handler_itself_is_high_and_names_the_handler() {
    let source = lines(&[
        "void on_alarm(int sig) { syslog(LOG_INFO, \"alarm\"); }",
        "int main(void) { signal(SIGALRM, on_alarm); return 0; }",
    ]);
    let all = findings(&graph_of_files(&[("a.c", source.as_str())]));
    let call = all
        .iter()
        .find(|f| f.rule == "signal-unsafe-call")
        .expect("unsafe call");
    assert_eq!(call.severity, Severity::High);
    assert_eq!(call.cwe, Some(479));
    assert!(call.message.contains("`syslog`"), "{}", call.message);
    assert!(call.message.contains("`on_alarm`"), "{}", call.message);
    assert!(call.message.contains("SIGALRM"), "{}", call.message);
}

#[test]
fn an_unsafe_call_reached_through_a_helper_is_reported_at_the_call() {
    let source = lines(&[
        "static void log_it(const char *m) {",
        "    syslog(LOG_ERR, \"%s\", m);",
        "}",
        "void on_term(int sig) {",
        "    log_it(\"terminating\");",
        "    _exit(1);",
        "}",
        "int main(void) { signal(SIGTERM, on_term); return 0; }",
    ]);
    let all = findings(&graph_of_files(&[("a.c", source.as_str())]));
    let rules: Vec<_> = all.iter().map(|f| (f.rule.as_str(), f.line)).collect();
    assert_eq!(rules, [("signal-unsafe-call", 2)]);
    assert_eq!(all[0].severity, Severity::Medium, "reached, not direct");
}

#[test]
fn sigaction_handlers_are_found() {
    let source = lines(&[
        "static void on_term(int sig) {",
        "    printf(\"bye\\n\");",
        "}",
        "int main(void) {",
        "    struct sigaction sa;",
        "    memset(&sa, 0, sizeof(sa));",
        "    sa.sa_handler = on_term;",
        "    sigaction(SIGTERM, &sa, NULL);",
        "    return 0;",
        "}",
    ]);
    assert_eq!(found(&source), [("signal-unsafe-call".to_string(), 2)]);
}

#[test]
fn async_signal_safe_calls_are_fine() {
    let source = lines(&[
        "void on_int(int sig) {",
        "    write(2, \"x\", 1);",
        "    _exit(1);",
        "}",
        "int main(void) { signal(SIGINT, on_int); return 0; }",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn ignoring_a_signal_installs_no_handler() {
    let source = lines(&[
        "int main(void) {",
        "    signal(SIGPIPE, SIG_IGN);",
        "    printf(\"ready\\n\");",
        "    return 0;",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn a_plain_global_set_by_a_handler_and_read_by_the_program_is_a_signal_race() {
    let source = lines(&[
        "int got_signal;",
        "void on_int(int sig) {",
        "    got_signal = 1;",
        "}",
        "int main(void) {",
        "    signal(SIGINT, on_int);",
        "    while (!got_signal)",
        "        pause();",
        "    return 0;",
        "}",
    ]);
    assert_eq!(found(&source), [("signal-handler-race".to_string(), 3)]);
}

#[test]
fn a_handler_setting_a_plain_flag_is_low_and_storing_data_is_medium() {
    let source = lines(&[
        "int got_signal;",
        "char *last_name;",
        "void on_int(int sig) {",
        "    got_signal = 1;",
        "    last_name = current_name;",
        "}",
        "int main(void) {",
        "    signal(SIGINT, on_int);",
        "    while (!got_signal)",
        "        pause();",
        "    return puts(last_name);",
        "}",
    ]);
    let all = findings(&graph_of_files(&[("a.c", source.as_str())]));
    let severities: Vec<_> = all.iter().map(|f| (f.line, f.severity)).collect();
    assert_eq!(severities, [(4, Severity::Low), (5, Severity::Medium)]);
}

#[test]
fn a_volatile_sig_atomic_t_flag_is_fine() {
    let source = lines(&[
        "static volatile sig_atomic_t got_signal;",
        "void on_int(int sig) {",
        "    got_signal = 1;",
        "}",
        "int main(void) {",
        "    signal(SIGINT, on_int);",
        "    while (!got_signal)",
        "        pause();",
        "    return 0;",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn checking_a_path_then_opening_it_is_toctou() {
    let source = lines(&[
        "int f(const char *path) {",
        "    if (access(path, W_OK) != 0)",
        "        return -1;",
        "    int fd = open(path, O_WRONLY);",
        "    return fd;",
        "}",
    ]);
    let all = findings(&graph_of_files(&[("a.c", source.as_str())]));
    let rules: Vec<_> = all.iter().map(|f| (f.rule.as_str(), f.line)).collect();
    assert_eq!(rules, [("toctou", 4)]);
    assert_eq!(all[0].cwe, Some(367));
    assert!(all[0].message.contains("`access`"), "{}", all[0].message);
    assert!(all[0].message.contains("line 2"), "{}", all[0].message);
}

#[test]
fn checking_one_path_and_opening_another_is_fine() {
    let source = lines(&[
        "int f(const char *dir, const char *file) {",
        "    if (access(dir, X_OK) != 0)",
        "        return -1;",
        "    return open(file, O_RDONLY);",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn verifying_the_opened_file_with_fstat_is_fine() {
    let source = lines(&[
        "int f(const char *path) {",
        "    struct stat a, b;",
        "    if (lstat(path, &a) != 0)",
        "        return -1;",
        "    int fd = open(path, O_RDONLY | O_NOFOLLOW);",
        "    if (fstat(fd, &b) != 0 || a.st_ino != b.st_ino)",
        "        return -1;",
        "    return fd;",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn making_a_directory_that_was_missing_is_not_reported() {
    let source = lines(&[
        "void f(const char *dir) {",
        "    struct stat st;",
        "    if (stat(dir, &st) != 0)",
        "        mkdir(dir, 0700);",
        "}",
    ]);
    assert_eq!(found(&source), []);
}

#[test]
fn copying_the_same_user_buffer_twice_is_a_double_fetch() {
    let source = lines(&[
        "static long f(void __user *arg) {",
        "    struct hdr h;",
        "    if (copy_from_user(&h, arg, sizeof(h)))",
        "        return -EFAULT;",
        "    buf = kmalloc(h.len, GFP_KERNEL);",
        "    if (copy_from_user(buf, arg, h.len))",
        "        return -EFAULT;",
        "    return 0;",
        "}",
    ]);
    assert_eq!(found(&source), [("double-fetch".to_string(), 6)]);
}

#[test]
fn reading_a_user_field_then_the_whole_struct_is_a_double_fetch() {
    let source = lines(&[
        "static long f(struct req __user *uarg) {",
        "    u32 len;",
        "    if (get_user(len, &uarg->len))",
        "        return -EFAULT;",
        "    if (copy_from_user(k, uarg, sizeof(*k)))",
        "        return -EFAULT;",
        "    return use(k, len);",
        "}",
    ]);
    assert_eq!(found(&source), [("double-fetch".to_string(), 5)]);
}

#[test]
fn copying_different_user_pointers_is_fine() {
    let source = lines(&[
        "static long f(void __user *a, void __user *b) {",
        "    if (copy_from_user(&x, a, sizeof(x)))",
        "        return -EFAULT;",
        "    if (copy_from_user(&y, b, sizeof(y)))",
        "        return -EFAULT;",
        "    return 0;",
        "}",
    ]);
    assert_eq!(found(&source), []);
}
