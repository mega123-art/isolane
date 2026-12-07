//! Fixed Phase 1 init process for gVisor bundles.
//!
//! The init program is a fixed argv list, never a shell command string. The OCI
//! config therefore contains exactly these arguments and no shell.
//!
//! `/bin/sleep infinity` was verified against the Phase 1 rootfs on the HP on
//! 2026-12-08 with `scripts/verify-rootfs-init.sh` (BusyBox v1.37.0, gVisor
//! `runsc release-20261130.0`, rc 143 after 2349 ms with the control gate
//! passing). The fallback `2147483647` is kept for a rootfs whose BusyBox
//! rejects `infinity`. See `docs/phase1-runtime-contract.md`.

/// The init executable inside the rootfs.
pub const INIT_PROGRAM: &str = "/bin/sleep";

/// Init argv, passed as separate values. Never join this into a shell string.
pub const INIT_ARGV: [&str; 2] = [INIT_PROGRAM, "infinity"];

/// Fallback argv for a rootfs whose BusyBox does not accept `infinity`.
pub const INIT_ARGV_FALLBACK: [&str; 2] = [INIT_PROGRAM, "2147483647"];

/// Fixed, empty init environment. Nothing is inherited from the host.
pub const INIT_ENV: [&str; 0] = [];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_argv_is_a_fixed_list() {
        assert_eq!(INIT_ARGV, ["/bin/sleep", "infinity"]);
        assert_eq!(INIT_ARGV_FALLBACK, ["/bin/sleep", "2147483647"]);
        assert_eq!(INIT_ARGV[0], INIT_PROGRAM);
        assert_eq!(INIT_ARGV_FALLBACK[0], INIT_PROGRAM);
    }

    #[test]
    fn init_argv_has_no_shell_syntax() {
        for argument in INIT_ARGV.iter().chain(INIT_ARGV_FALLBACK.iter()) {
            assert!(
                !argument.contains([' ', ';', '|', '&', '$']),
                "argv entries must be single tokens, got {argument:?}"
            );
        }
    }

    #[test]
    fn init_environment_is_empty() {
        assert!(INIT_ENV.is_empty());
    }
}
