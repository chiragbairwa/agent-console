//! Port of `src/ssh.ts`. The shared runner types are here; the rest is not ported yet.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// The result of one command. A non-zero code is a result, not an error.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExecResult {
    pub out: String,
    pub err: String,
    pub code: i32,
}

pub type BoxFut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Runs a command (`cmd[0]` is the program) with optional stdin and timeout in ms.
/// The TS `Spawner` type.
pub type Spawner = Arc<dyn Fn(Vec<String>, Option<String>, Option<u64>) -> BoxFut<'static, ExecResult> + Send + Sync>;
