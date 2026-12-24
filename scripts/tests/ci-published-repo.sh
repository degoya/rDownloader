#!/usr/bin/env bash
#
# scripts/ci-published-repo.sh's apt half against stubs (`apt-get`, `apt-cache`, `curl`,
# `useradd`, `runuser`, `rdownloader`) under a scratch root: the key and the .sources file are
# fetched from the base URL and a `trusted=` in it is refused; the newest version must be the
# expected one, waited for while Pages publishes it; with an earlier release it is installed first, started, given a marker, upgraded
# and started again with the marker kept; one the repository no longer keeps falls back to the
# newest with a warning; the removal must leave the database (RD-1120-07). The stub `runuser`
# lets the tester write only below its home and into folders it made itself, as a real one does
# with root's 0700 `mktemp -d` (RD-1130-05). The dnf half differs in the package manager's
# commands; the stub `dnf` fails a look at the signed metadata without `-y`, as dnf does when CI
# answers its key import question with no (RD-1130-05). A file Pages does not serve at the first
# try is fetched a second time, and one it does not serve twice stops the check (RD-1580-16).
#
# Some of the stand-in services ignore SIGTERM on purpose. The test ends every process of its own
# by its number, however it ends itself: it runs itself again in three ways that leave one behind
# (it fails, SIGINT, SIGTERM) and looks (RD-1660-08).
#
#   scripts/tests/ci-published-repo.sh
#   scripts/tests/ci-published-repo.sh --leave failed|held <folder>   # its own second run
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
leave=""
if [[ "${1:-}" == --leave ]]; then leave="$2" SCRATCH="$(mktemp -d "$3/leave.XXXXXX")"; else SCRATCH="$(mktemp -d)"; fi
running=""
# The processes of this test, one number per line: those whose command line names its scratch
# folder, which no other process does. Asked anew before each signal, so that a number the
# system gave to somebody else meanwhile is never one of them.
ours() {
    local pid args
    while read -r pid args; do
        [[ "$args" != *"$SCRATCH/"* ]] || echo "$pid"
    done < <(/usr/bin/ps -ewwo pid=,args=)
}
# Ends them. A script under test that is still running first, since it would start the next; then
# two looks in a row have to find none, as a process shows its command line only a moment after it
# was started.
end_ours() {
    local pid pids quiet=0 looks=1
    if [[ -n "$running" ]]; then
        # Not waited for yet, so the number is still its own.
        kill -KILL "$running" 2> /dev/null || true
        wait "$running" 2> /dev/null || true
        running="" looks=2
    fi
    for _ in $(seq 100); do
        pids="$(ours)"
        if [[ -z "$pids" ]]; then
            quiet=$((quiet + 1))
            [[ "$quiet" -lt "$looks" ]] || return 0
        else
            quiet=0
            for pid in $pids; do kill -KILL "$pid" 2> /dev/null || true; done
        fi
        sleep 0.05
    done
    echo "ci-published-repo: still running: $(ours | paste -sd' ' -)" >&2
}
# shellcheck disable=SC2329  # the EXIT trap calls it
cleanup() {
    trap '' INT TERM HUP
    end_ours
    rm -rf "$SCRATCH"
}
trap cleanup EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM
# shellcheck source=lib/expect.sh
source "$ROOT/scripts/tests/lib/expect.sh"

export FAKE="$SCRATCH/fake" RD_PUBLISHED_REPO_FS="$SCRATCH/fs" RD_PUBLISHED_REPO_WAIT=0 RD_PUBLISHED_REPO_POLL=0
export RD_PUBLISHED_REPO_RETRY=0 TMPDIR="$SCRATCH/tmp"
mkdir -p "$FAKE" "$SCRATCH/bin" "$TMPDIR"
cat > "$SCRATCH/bin/apt-get" <<'EOF'
#!/usr/bin/env bash
echo "apt-get $*" >> "$FAKE/calls"
newest="$(sort -V "$FAKE/versions" | tail -n 1)"
case "$*" in
    *"curl ca-certificates"*) ;;
    *--only-upgrade*) echo "$newest" > "$FAKE/installed" ;;
    *"rdownloader="*) args="$*"; echo "${args##*rdownloader=}" > "$FAKE/installed" ;;
    install*rdownloader) echo "$newest" > "$FAKE/installed" ;;
    purge*) rm -f "$FAKE/installed" ;;
esac
EOF
# apt-cache: the versions in $FAKE/versions; with $FAKE/late, 1.12.0 appears on the third look.
cat > "$SCRATCH/bin/apt-cache" <<'EOF'
#!/usr/bin/env bash
looks=$(( $(cat "$FAKE/looks" 2> /dev/null || echo 0) + 1 )); echo "$looks" > "$FAKE/looks"
[[ -f "$FAKE/late" && "$looks" -ge 3 ]] && echo 1.12.0 >> "$FAKE/versions"
while read -r version; do echo " rdownloader | $version | https://example.invalid/deb stable/main amd64 Packages"; done < <(sort -u "$FAKE/versions")
EOF
# curl: writes what -o asks for; the health check answers once the service wrote its database.
# With $FAKE/silent the service never answers.
# $FAKE/unserved holds `<n> <file name>`: the next n fetches of that file fail with curl's 22.
cat > "$SCRATCH/bin/curl" <<'EOF'
#!/usr/bin/env bash
echo "curl $*" >> "$FAKE/calls"
if [[ "$*" == *"/api/v1/health"* ]]; then
    [[ ! -f "$FAKE/silent" ]] || exit 7
    # Up to 30 s: under a full run's load the fake service took longer than the 5 s this was
    # (the 1.12.0 release chain, 2026-10-06). It answers once the service of this start is up:
    # the database alone is kept from the start before the upgrade, so a check on it answered
    # before the second start had written its call, and the call went missing (RD-1600-03).
    for _ in $(seq 1 300); do
        if [[ -f "$FAKE/up" && -s "$RD_PUBLISHED_REPO_FS/home/tester/.local/share/rdownloader/data/rdownloader.sqlite3" ]]; then
            rm -f "$FAKE/up"
            exit 0
        fi
        sleep 0.1
    done
    exit 7
fi
if [[ -f "$FAKE/unserved" ]]; then
    read -r left name < "$FAKE/unserved"
    if [[ "$*" == *"/$name "* && "$left" -gt 0 ]]; then
        echo "$(( left - 1 )) $name" > "$FAKE/unserved"
        echo "curl: (22) The requested URL returned error: 404" >&2
        exit 22
    fi
fi
while [[ $# -gt 0 ]]; do
    if [[ "$1" == -o ]]; then
        if [[ "$2" == *.sources && -f "$FAKE/sources" ]]; then cp "$FAKE/sources" "$2"; else echo "Signed-By: x" > "$2"; fi
    fi
    shift
done
EOF
# dnf: installs as the apt-get stub does; repoquery lists $FAKE/versions, but only with -y.
cat > "$SCRATCH/bin/dnf" <<'EOF'
#!/usr/bin/env bash
echo "dnf $*" >> "$FAKE/calls"
newest="$(sort -V "$FAKE/versions" | tail -n 1)"
case "$*" in
    *util-linux*) ;;
    *repoquery*)
        [[ " $* " == *" -y "* ]] \
            || { echo "Error: repomd.xml GPG signature verification error: Signing key not found" >&2; exit 1; }
        sort -u "$FAKE/versions" ;;
    *"rdownloader-"*) args="$*"; echo "${args##*rdownloader-}" > "$FAKE/installed" ;;
    install*rdownloader | upgrade*rdownloader) echo "$newest" > "$FAKE/installed" ;;
    remove*) rm -f "$FAKE/installed" ;;
esac
EOF
cat > "$SCRATCH/bin/useradd" <<'EOF'
#!/usr/bin/env bash
mkdir -p "$RD_PUBLISHED_REPO_FS/home/tester"
EOF
cat > "$SCRATCH/bin/runuser" <<'EOF'
#!/usr/bin/env bash
shift 3
export HOME="$RD_PUBLISHED_REPO_FS/home/tester"
if [[ "$1" == mktemp ]]; then
    "$@" | tee -a "$FAKE/tester-dirs"
    exit "${PIPESTATUS[0]}"
fi
if [[ "$1" == bash && "$2" == -c ]]; then
    while read -r target; do
        folder="$(dirname "$target")"
        [[ "$folder" == "$HOME"* ]] || grep -qxF -- "$folder" "$FAKE/tester-dirs" 2> /dev/null \
            || { echo "bash: line 1: $target: Permission denied" >&2; exit 1; }
    done < <(grep -o "> '[^']*'" <<< "$3" | sed "s/^> '//; s/'\$//")
fi
exec "$@"
EOF
cat > "$SCRATCH/bin/rdownloader" <<'EOF'
#!/usr/bin/env bash
case "$1" in
    --version) echo "rdownloader $(cat "$FAKE/installed")" ;;
    serve)
        echo "serve $(cat "$FAKE/installed")" >> "$FAKE/calls"
        # A service that outlives SIGTERM, standing in for one the container never reaps: `ps`
        # below calls it a zombie, `kill -0` keeps answering for it. It ignores the signal before
        # its database exists, since the database is what the health check answers on: written
        # first, a SIGTERM on a busy machine could come before the trap and end it (RD-1600-03).
        rounds=30
        if [[ -f "$FAKE/stubborn" ]]; then
            trap '' TERM
            rounds=120
        fi
        mkdir -p "$HOME/.local/share/rdownloader/data"
        echo sqlite > "$HOME/.local/share/rdownloader/data/rdownloader.sqlite3"
        touch "$FAKE/up"
        # Not for ever, and never `exec sleep`: its command line says whose it is (ours).
        for ((round = 0; round < rounds; round++)); do sleep 1; done ;;
esac
EOF
# ps: a zombie while $FAKE/zombie exists, the real one otherwise.
cat > "$SCRATCH/bin/ps" <<'EOF'
#!/usr/bin/env bash
if [[ -f "$FAKE/zombie" ]]; then echo "Z"; exit 0; fi
exec /usr/bin/ps "$@"
EOF
chmod +x "$SCRATCH/bin/"*
export PATH="$SCRATCH/bin:$PATH"
BASE=https://example.invalid/packages
# The script under test in the background and waited for: a signal reaches a waiting shell at
# once, one that runs a command only behind it. Sets $status and $output, as run_status does.
published() {
    end_ours
    rm -rf "$RD_PUBLISHED_REPO_FS" "$FAKE/calls" "$FAKE/installed" "$FAKE/looks" "$FAKE/tester-dirs" "$FAKE/up"
    mkdir -p "$RD_PUBLISHED_REPO_FS/etc/apt/sources.list.d" "$RD_PUBLISHED_REPO_FS/etc/yum.repos.d"
    "$ROOT/scripts/ci-published-repo.sh" "$@" > "$SCRATCH/output" 2>&1 &
    running=$!
    status=0
    wait "$running" || status=$?
    running=""
    output="$(cat "$SCRATCH/output")"
}
printf '%s\n' 1.10.1 1.11.0 > "$FAKE/versions"

# The second run: a service that ignores SIGTERM stays behind and the test fails, or the test is
# held at waiting for it until a signal comes.
if [[ -n "$leave" ]]; then
    touch "$FAKE/stubborn"
    [[ "$leave" != failed ]] || touch "$FAKE/zombie"
    published apt "$BASE" 1.11.0
    [[ -z "$(ours)" ]] || echo left > "$SCRATCH/../was-left"
    exit 1
fi

published apt "$BASE" 1.11.0 v1.10.1
expect_status "an upgrade from the release before" 0
expect_output "says so" "rdownloader 1.11.0 from $BASE (upgraded from 1.10.1), data kept"
expect_true "the key and the source file from the base URL" \
    'grep -q "curl -fsSL $BASE/rdownloader.asc -o" "$FAKE/calls" && grep -q "curl -fsSL $BASE/rdownloader.sources -o" "$FAKE/calls"'
expect "the older one installed and started, upgraded, the newest started" \
    "apt-get install -y --allow-downgrades rdownloader=1.10.1|serve 1.10.1|apt-get install -y --only-upgrade rdownloader|serve 1.11.0|apt-get purge -y rdownloader" \
    "$(grep -E '^(serve|apt-get install -y --|apt-get purge)' "$FAKE/calls" | paste -sd'|' -)"
expect_true "the database is still there after the removal" '[[ -s "$RD_PUBLISHED_REPO_FS/home/tester/.local/share/rdownloader/data/rdownloader.sqlite3" ]]'
expect_true "the service's log went to a folder the tester made, removed at the end" \
    'run_dir="$(cat "$FAKE/tester-dirs")" && [[ -n "$run_dir" && ! -e "$run_dir" ]]'

published dnf "$BASE" 1.11.0 v1.10.1
expect_status "an upgrade from the release before through dnf" 0
expect_output "says so" "rdownloader 1.11.0 from $BASE (upgraded from 1.10.1), data kept"
expect_true "the metadata looked at with -y, so dnf imports the repository's key" 'grep -q "^dnf -y repoquery --refresh" "$FAKE/calls"'
expect "the older one installed and started, upgraded, the newest started" \
    "dnf install -y rdownloader-1.10.1|serve 1.10.1|dnf upgrade -y rdownloader|serve 1.11.0|dnf remove -y rdownloader" \
    "$(grep -E '^(serve|dnf (install|upgrade|remove) -y rdownloader)' "$FAKE/calls" | paste -sd'|' -)"

published apt "$BASE" 1.11.0
expect_status "a fresh install" 0
expect_output "says so" "(fresh install), data kept"

published apt "$BASE" 1.11.0 v1.9.0
expect_status "a release the repository no longer keeps" 0
expect_output "warns" "::warning::the repository keeps no 1.9.0 any more"
expect_true "and installs the newest alone" '! grep -q "rdownloader=1.9.0" "$FAKE/calls"'

# Pages publishes late: the expected version appears on the third look.
echo late > "$FAKE/late"
RD_PUBLISHED_REPO_WAIT=60 published apt "$BASE" 1.12.0
expect_status "a version Pages publishes late is waited for" 0
expect "looked at three times" "3" "$(cat "$FAKE/looks")"
rm -f "$FAKE/late" "$FAKE/looks"
printf '%s\n' 1.10.1 1.11.0 > "$FAKE/versions"

published apt "$BASE" 1.12.0
expect_status "a repository the release did not move" 1
expect_output "is named" "the repository carries 1.11.0, the release was 1.12.0"

printf 'Types: deb\nTrusted=yes\n' > "$FAKE/sources"
published apt "$BASE"
expect_status "a source file that trusts without a signature" 1
expect_output "is refused" "trusts the repository without its signature"
rm -f "$FAKE/sources"

# RD-1580-16: Pages still publishing when the job starts; a file is fetched a second time, once.
for file in rdownloader.asc rdownloader.sources; do
    echo "1 $file" > "$FAKE/unserved"
    published apt "$BASE" 1.11.0
    expect_status "$file not served at the first try: the check goes on" 0
    expect_output "and says that it tried again" "::warning::$BASE/$file was not served; one more try"
    expect "fetched twice" "2" "$(grep -c "^curl -fsSL $BASE/$file " "$FAKE/calls")"
done
echo "1 rdownloader.repo" > "$FAKE/unserved"
published dnf "$BASE" 1.11.0
expect_status "the .repo file not served at the first try: the check goes on" 0
echo "2 rdownloader.sources" > "$FAKE/unserved"
published apt "$BASE" 1.11.0
expect_status "a file not served twice stops the check" 1
expect_output "naming it" "::error::$BASE/rdownloader.sources was not served, twice"
expect "after two tries, not more" "2" "$(grep -c "^curl -fsSL $BASE/rdownloader.sources " "$FAKE/calls")"
expect_true "and before anything was installed" '! grep -q "apt-get install -y --" "$FAKE/calls"'
rm -f "$FAKE/unserved"

published zypper "$BASE"
expect_status "an unknown package manager" 2

# A service the container keeps as a zombie: stopped is stopped (RD-1130-05, 1.14.0's channels run).
printf '%s\n' 1.11.0 > "$FAKE/versions"
touch "$FAKE/stubborn" "$FAKE/zombie"
SECONDS=0
published apt "$BASE" 1.11.0
expect_status "a service left a zombie counts as stopped" 0
expect_true "and the check does not wait for it" '(( SECONDS < 15 ))'
rm -f "$FAKE/zombie"
RD_PUBLISHED_REPO_STOP_WAIT=2 published apt "$BASE" 1.11.0
expect_status "a service that does not stop fails the check" 1
expect_output "naming it" "did not stop within"
expect "and does not leave it behind" "" "$(ours)"
rm -f "$FAKE/stubborn"
touch "$FAKE/silent"
published apt "$BASE" 1.11.0
expect_status "a service that never answers fails the check" 1
expect "and is not left behind either" "" "$(ours)"
rm -f "$FAKE/silent"

# RD-1660-08: the test itself leaves none, whether it fails or is interrupted.
second="$TMPDIR/second"
service_of_second() {
    local pid args
    while read -r pid args; do
        [[ "$args" != *"$second/"*"/bin/rdownloader serve"* ]] || echo "$pid"
    done < <(/usr/bin/ps -ewwo pid=,args=)
}
for way in failed INT TERM; do
    rm -rf "$second"
    mkdir -p "$second"
    how=held
    [[ "$way" != failed ]] || how=failed
    # A background process starts with SIGINT ignored for good: without job control, and also when
    # this test was started that way itself, as a detached check does it (RD-1660-08).
    set -m
    env --default-signal=INT "$ROOT/scripts/tests/ci-published-repo.sh" --leave "$how" "$second" > "$SCRATCH/second.log" 2>&1 &
    running=$!
    set +m
    if [[ "$way" != failed ]]; then
        for _ in $(seq 300); do
            [[ -z "$(service_of_second)" ]] || { echo left > "$second/was-left"; break; }
            sleep 0.1
        done
        kill -s "$way" "$running"
    fi
    status=0
    wait "$running" || status=$?
    running=""
    output="$(cat "$SCRATCH/second.log")"
    case "$way" in failed) ended=1 ;; INT) ended=130 ;; TERM) ended=143 ;; esac
    expect_status "the test ended by: $way" "$ended"
    expect_true "with a service that would have stayed" '[[ -s "$second/was-left" ]]'
    expect "none of its processes is left" "" "$(ours)"
    rm -f "$second/was-left"
    expect "nor its folder" "" "$(ls "$second")"
done

finish_tests "ci-published-repo"
