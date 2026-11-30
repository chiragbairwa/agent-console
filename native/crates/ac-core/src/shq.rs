//! Port of `src/shq.ts`.

/// Quote one argument for a POSIX shell. The result is one literal word.
pub fn shq(arg: &str) -> String {
    format!("'{}'", arg.replace('\'', r"'\''"))
}

/// Quote each argument and join them with spaces.
pub fn sh_join<S: AsRef<str>>(args: &[S]) -> String {
    args.iter()
        .map(|a| shq(a.as_ref()))
        .collect::<Vec<_>>()
        .join(" ")
}
