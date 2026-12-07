# Phase 1 runtime and file-transfer contract

This records the decisions that Unit 2 pins down for the runtime code that lands
later (Units 6 and 7). It is a binding contract, not a description of the
current adapter: `backend-gvisor` contains only the fixed init constants and
`backend-conformance` is empty at this point in the phase.

## 1. Fixed init process

Phase 1 uses a fixed init program and argv:

```rust
INIT_ARGV = ["/bin/sleep", "infinity"]
```

- argv is an OCI list. Nothing is joined into a shell command string, so no word
  splitting, quoting or shell metacharacter can reinterpret it.
- The init environment is fixed and empty: `env: []`. Nothing is inherited from
  the daemon or the host.
- If a rootfs BusyBox rejects `infinity`, the fallback is
  `["/bin/sleep", "2147483647"]` (about 68 years). Choose once per rootfs, never
  per request.

### Rootfs requirement

The rootfs must contain a working `/bin/sleep`. In the Phase 1 image
(`python:3.12-alpine`) it is a symlink:

```
/bin/sleep -> /bin/busybox
```

The rootfs builder must preserve symlinks. The Phase 0/1 builder pipeline
(`docker export | tar -x -C rootfs`) does; both the observed bundles
(`~/isolane/bundle/rootfs` and `~/sandboxlab/bundle-a/rootfs`) contain the
symlink. Do not resolve or copy the BusyBox multicall binary over `/bin/sleep`.

### Verified on the HP (08 Dec 2026)

Reproduced by this session over SSH with
`scripts/verify-rootfs-init.sh ~/isolane/bundle/rootfs`, inside a real gVisor
sandbox (`docker run --runtime=runsc`, the Phase 1 rootfs bind-mounted
read-only, `chroot`, `timeout 2 /bin/sleep <arg>`):

| Rootfs | BusyBox | Argument | Result | Elapsed |
|---|---|---|---|---|
| `~/isolane/bundle/rootfs` | v1.37.0 | `infinity` | ran until timeout, rc 143 | 2349 ms |
| same | same | `nonsense` (control) | rc 1, failed fast | script gate passed |

The script prints the symlink and BusyBox version, runs the control first, and
only then tries `infinity`. A pass requires the control to fail fast, so the
elapsed time is meaningful.

Conditions: HP Pavilion 15-eg3xxx, Ubuntu 26.04.1, kernel 7.0.0-43-generic,
`runsc release-20261130.0`. The rootfs is a `python:3.12-alpine` export; its
`/bin/sleep` is a symlink to BusyBox.

Phase 1 uses `infinity` on this rootfs. The fallback
`["/bin/sleep", "2147483647"]` is kept for a rootfs whose BusyBox rejects
`infinity`. The choice is per rootfs, never per request.

## 2. Client exec environment

Phase 1 does not inherit the host environment for `exec`.

- If the client does not supply `PATH`, the daemon uses the fixed default
  `/usr/local/bin:/usr/bin:/bin` (`isolane_core::DEFAULT_EXEC_PATH`).
- A client-supplied `PATH` is used verbatim, including an explicitly empty
  value (`PATH=` remains empty, not replaced by the default).
- Empty `PATH` elements remain empty. Under the usual POSIX search rules an
  empty element — including a leading, trailing, or doubled colon — can mean
  current-directory lookup. Phase 1 does not rewrite the client's value, so the
  client owns that risk.
- Executable resolution happens **inside the sandbox**, against the sandbox
  rootfs. The daemon must not resolve a bare program name with the host's
  `PATH`, host `stat`, or host `which`; the sandbox sees only its own filesystem.
- The resolver (`isolane_core::exec_path`) is a pure function of the request. It
  never reads the daemon's `PATH`.
- The rest of the exec environment policy lands with Unit 7 streaming; when in
  doubt, an omitted variable stays unset rather than being inherited.

The runtime PATH test belongs to Unit 7 and is **not** implemented in this unit.

## 3. PutFile publication and ownership

Unit 7 implements this; this section fixes the behaviour it must have.

`PutFileStart.expected_size` is optional. When present, the server compares it
with the Phase 1 per-transfer limit (1 GiB) before writing the first byte and
rejects an oversized declaration. When absent, the same limit is still enforced
while streaming. Chunks are non-empty and at most 64 KiB.

### Publication

Primary path, where supported: `O_TMPFILE` in the destination directory, write
the payload, `fsync`, then publish atomically with `linkat`. The destination name
never refers to a partially written file.

Phase 1 fallback (filesystems without usable `O_TMPFILE`): create a hidden
temporary file `.isolane-put-<random>` in the destination directory with mode
`0600`, write, `fsync`, then publish with `linkat` (or `rename` where the
platform requires it), and remove the temporary file on every path, including
errors and cancellation.

Race limitations of the fallback, to be documented in the Unit 7 implementation:

- the hidden temporary name is observable to a process that can list the
  directory;
- there is a time-of-check/time-of-use window between destination validation and
  publication;
- if the destination name is created concurrently, `linkat` fails rather than
  silently replacing it; a `rename` fallback replaces it, and that difference
  must be stated in the API contract;
- a daemon crash between `fsync` and unlink can leave a hidden file; a startup
  sweep removes stale `.isolane-put-*` files in sandbox-owned directories.

### Final file

- mode `0644`;
- owned by the daemon (root in Phase 1);
- contents are not executable;
- overwriting a file owned by the workload user is still allowed because the
  daemon is root; that is an operator-controlled capability, not a client right.

### Ownership limitation

A **non-root** workload cannot modify an uploaded file in Phase 1: mode `0644`
with a root owner means the workload cannot open it for writing or truncate it.
This is an accepted demo limitation, not an accident. Two boundaries must be
stated honestly:

- a workload running as root inside the sandbox *can* modify the file; Phase 1
  does not claim otherwise;
- a workload that can write the containing directory can unlink the file even
  though it cannot modify its contents. The Unit 7 implementation should place
  uploads in daemon-owned directories unless the request explicitly targets a
  writable directory.

Making uploads writable by the workload is deferred; when it lands it needs an
explicit ownership/mode policy rather than a silent `chown`.

## 4. Scope status

| Item | Status in this repository |
|---|---|
| Fixed init argv/env constants | Implemented in `backend-gvisor::init` with unit tests |
| Rootfs `/bin/sleep` verification | Performed on the HP; reproducible script added |
| Rootfs builder | Not implemented yet (Unit 6). The builder requirement above is binding |
| Client exec PATH default | Implemented in `isolane_core::exec` with unit tests |
| Full exec environment policy | Unit 7 |
| `PutFile` publication/ownership | Unit 7; contract above is binding |
