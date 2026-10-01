#!/usr/bin/env bash
# Run raptop for the README demo inside a bubblewrap sandbox: its own PID
# namespace (only the demo workload below is visible), a neutral hostname and
# user, and an empty home, so the recording shows nothing about the machine it
# was made on beyond its hardware.
set -euo pipefail

raptop=$(realpath "${1:-target/release/raptop}")
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# Keep only system-wide PATH entries: no home directory or per-user profile.
path=$(tr ':' '\n' <<<"$PATH" | grep -vE '^/home/|/per-user/|^$' | paste -sd: -)

printf 'root:x:0:0:root:/root:/bin/sh\ndemo:x:1000:100:demo:/home/demo:/bin/sh\n' >"$tmp/passwd"
printf 'root:x:0:\nusers:x:100:demo\n' >"$tmp/group"

# Demo workload: some CPU, memory and disk activity. Each job is started in
# its own session and orphaned, so the sandbox's init reaps it, not raptop.
cat >"$tmp/workload.sh" <<'WORK'
#!/usr/bin/env bash
job() { setsid bash -c "$1" </dev/null >/dev/null 2>&1 & }
job 'exec python3 -c "
import hashlib, time
while True:
    end = time.time() + 0.6
    while time.time() < end:
        hashlib.sha256(b\"x\" * 65536).digest()
    time.sleep(0.4)
"'
job 'exec python3 -c "import time; b = b\"\\x01\" * (600 << 20); time.sleep(10**9)"'
job 'cd /tmp && exec python3 -m http.server --bind 127.0.0.1 8000'
job 'while :; do dd if=/dev/zero of=$HOME/blob bs=1M count=200 status=none; rm -f $HOME/blob; sleep 1; done'
job 'while :; do find /nix/store -maxdepth 1 >/dev/null; sleep 0.5; done'
job 'exec sleep infinity'
mkdir -p "$HOME/.config/raptop"
printf 'hidden_mounts = ["/tmp/raptop", "/usr/bin", "/bin", "/etc/passwd", "/etc/group"]\n' \
  >"$HOME/.config/raptop/config.toml"
exec "$@"
WORK
chmod +x "$tmp/workload.sh"

exec bwrap \
  --unshare-pid --unshare-uts --unshare-ipc --unshare-user \
  --uid 1000 --gid 100 --hostname raptop-demo \
  --ro-bind / / \
  --dev-bind /dev /dev --proc /proc \
  --tmpfs /home --dir /home/demo --tmpfs /root --tmpfs /tmp \
  --tmpfs /run --ro-bind-try /run/current-system /run/current-system \
  --ro-bind "$tmp/passwd" /etc/passwd --ro-bind "$tmp/group" /etc/group \
  --ro-bind "$raptop" /tmp/raptop --ro-bind "$tmp/workload.sh" /tmp/workload.sh \
  --clearenv --setenv HOME /home/demo --setenv USER demo --setenv SHELL /bin/sh \
  --setenv TERM "${TERM:-xterm-256color}" --setenv COLORTERM truecolor \
  --setenv PATH "$path" --setenv LANG C.UTF-8 \
  --die-with-parent \
  /tmp/workload.sh /tmp/raptop "${@:2}"
