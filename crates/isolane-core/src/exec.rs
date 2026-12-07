//! Fixed process defaults that every backend must agree on.
//!
//! Phase 1 does not inherit the daemon's or the host's environment. These
//! values are the backend-neutral contract; the gVisor adapter and the exec
//! streaming layer (Unit 7) consume them.

/// PATH used for client `exec` when the client does not supply one.
///
/// The host process environment is never consulted. A client-supplied PATH is
/// used verbatim, including an explicit empty value.
pub const DEFAULT_EXEC_PATH: &str = "/usr/local/bin:/usr/bin:/bin";

/// Resolve the PATH for a client `exec` request.
///
/// `None` means the client did not supply PATH, so the fixed Phase 1 default
/// applies. `Some(value)` is used exactly as given.
pub fn exec_path(client_path: Option<&str>) -> &str {
    match client_path {
        Some(path) => path,
        None => DEFAULT_EXEC_PATH,
    }
}
