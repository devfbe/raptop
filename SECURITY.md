# Security policy

## Supported versions

raptop is young; security fixes go into the latest release only.

| Version | Supported |
|---------|-----------|
| 0.1.x   | ✅        |

## Reporting a vulnerability

Please **do not open a public issue** for security problems. Report them
privately through GitHub's security advisories:
[Report a vulnerability](https://github.com/devfbe/raptop/security/advisories/new).

Include what you found, how to reproduce it, and which version (or commit) and
system you used. You can expect an answer within a week. Once a fix is
released, the advisory is published, crediting you unless you prefer
otherwise.

## Scope

raptop is often run with elevated privileges and handles data that other
users control, so these areas matter most:

- **Signals.** raptop sends signals to processes the user picks. A bug that
  lets it signal a different process than the one selected — for example
  after a PID was reused — or a process group, is a vulnerability.
- **Reading `/proc` and `/sys`.** Process names, command lines, environments,
  mount points, container names and similar strings are chosen by other users
  or containers. Anything that lets such a string inject terminal escape
  sequences, crash raptop, or make it read or write files it should not, is a
  vulnerability. The same goes for the container runtime API sockets raptop
  queries.
- **Files raptop writes.** The config file, exports (`0600`) and the debug
  log (`0600`, opened without following symlinks). Being tricked into writing
  elsewhere, or with wider permissions, is a vulnerability.

Information that raptop shows only because the user running it may read it
anyway (as root, everything in `/proc`) is not.
