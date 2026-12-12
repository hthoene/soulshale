#!/usr/bin/env bash
# The fast checks of .github/workflows/ci.yml: formatting, the provenance scan, the package
# check, the generated-file checks (codegen, egg with the configuration reference, parity
# goldens, the ABI snapshots with the C header and the plugin SDK's event views) and clippy with
# the clean-code rules over the packages the change can affect (`cargo xtask lints --since`,
# see `cargo xtask affected`): what the change since its merge base with origin/dev touches and
# every package depending on it. Keep in sync with ci.yml, which lints the whole workspace.
# Not here, only in the full check (the train's test suite and ci.yml): the tests, among them
# the parity scenarios (`cargo xtask parity quick` runs their quick tier by hand), and the
# binary size check (`cargo xtask size`). QUICK_CHECK_BASE=<rev> sets the base; when no base
# is found, the whole workspace is linted.
set -uo pipefail
cd "$(dirname "$0")/.."

# On a shared build machine, set QUICK_CHECK_SLOTS to a directory: the checks of the committed
# HEAD then run in one of QUICK_CHECK_SLOT_COUNT (default 4) persistent worktrees below it, each
# with its own target directory (#519). Checks from different checkouts never wait for each
# other's cargo lock, and since a slot only rewrites the files that differ from its last run,
# its build stays warm: a fresh worktree or a target directory shared across checkouts rebuilds
# every workspace crate.
#
# A check never fails because a folder it needs was deleted under it (a disk cleanup, #7485):
# every step runs through scripts/infra-retry.sh, which repeats a step once that failed because
# its target directory or the data cache vanished, and reports such failures as infrastructure
# failures (exit 75), never as check failures. A slot deleted before or during a check is made
# anew, and a check whose slot vanished under it (exit 76) runs once more in a fresh one.
#
# Takes the lock of slot $1 on fd 9 (with -n in $2: only if free). A lock file deleted and made
# anew while it was waited for is taken again: else two checks would share the slot.
take_slot() {
    local lock=$QUICK_CHECK_SLOTS/slot$1.lock
    while :; do
        exec 9>"$lock" || return 76
        # shellcheck disable=SC2086
        flock ${2:-} 9 || return 1
        [ "$(stat -L -c %d:%i /dev/fd/9)" = "$(stat -c %d:%i "$lock" 2>/dev/null)" ] && return 0
    done
}
slot_check() {
    local root=$QUICK_CHECK_SLOTS count=${QUICK_CHECK_SLOT_COUNT:-4}
    local sha src start n i='' slot rc
    sha=$(git rev-parse HEAD) || return 97
    src=$(pwd -P)
    mkdir -p "$root" || return 76
    (
        flock 8
        [ -d "$root/repo.git" ] || git init -q --bare "$root/repo.git"
    ) 8>"$root/init.lock" || return 76
    # The same checkout usually gets the same slot again: the least to rebuild.
    start=$(($(printf %s "$src" | cksum | cut -d' ' -f1) % count))
    for ((n = 0; n < count; n++)); do
        if take_slot $(((start + n) % count)) -n; then
            i=$(((start + n) % count))
            break
        fi
    done
    if [ -z "$i" ]; then
        i=$start
        echo "(all $count quick-check slots busy: waiting for slot $i)"
        take_slot "$i" || return 76
    fi
    slot=$root/slot$i
    git -C "$root/repo.git" fetch -q --no-tags "$src" "+HEAD:refs/slots/$i" || return 76
    # A slot whose worktree entry in repo.git is gone (pruned, cleaned up) is made anew.
    if git -C "$slot" rev-parse --git-dir >/dev/null 2>&1 \
        && git -C "$slot" checkout -q -f --detach "$sha" && git -C "$slot" clean -q -fd; then
        :
    else
        rm -rf "$slot"
        git -C "$root/repo.git" worktree prune
        git -C "$root/repo.git" worktree add -q --detach "$slot" "$sha" || return 76
    fi
    echo "(quick-check slot $i: $slot)"
    # The lock on fd 9 stays held by the checks until they end.
    (cd "$slot" && QUICK_CHECK_SLOTS='' CARGO_TARGET_DIR="$root/target$i" exec bash scripts/quick-check.sh)
    rc=$?
    exec 9>&-
    return $rc
}
# The base of the change, found in the checkout itself (a slot has no origin/dev).
if [ -z "${QUICK_CHECK_BASE+set}" ]; then
    QUICK_CHECK_BASE=$(git merge-base HEAD origin/dev 2>/dev/null || git merge-base HEAD origin/main 2>/dev/null)
    export QUICK_CHECK_BASE
fi
if [ -n "${QUICK_CHECK_SLOTS:-}" ]; then
    slot_check
    rc=$?
    if [ $rc = 76 ]; then
        echo "!! INFRASTRUCTURE FAILURE, not a check failure: the quick-check slot vanished or could not be prepared"
        echo "!! running the whole check once more in a fresh slot"
        slot_check
        rc=$?
    fi
    if [ $rc = 75 ] || [ $rc = 76 ]; then
        echo "!! INFRASTRUCTURE FAILURE: the quick check could not run through, this says nothing about the code"
        exit 75
    fi
    exit $rc
fi

# Fewer parallel jobs when memory is short, and a compile killed by the OOM killer is repeated
# once instead of failing the check (#519).
. scripts/mem-guard.sh

status=0 infra=0
# Prune this checkout's stale build data first (#391); cheap when nothing is due.
cargo xtask clean-stale --auto || true
step() {
    local start=$SECONDS rc
    echo "== $*"
    if [ -f scripts/infra-retry.sh ]; then
        bash scripts/infra-retry.sh "$@"
        rc=$?
    else
        echo "!! INFRASTRUCTURE FAILURE, not a check failure: the checkout was deleted"
        rc=76
    fi
    case $rc in
    0) ;;
    75) infra=1 ;;
    76)
        # The checkout lost files: nothing more can run in it.
        [ -n "${fmt:-}" ] && { kill "$fmt" 2>/dev/null; rm -f "$fmt_log"; }
        exit 76
        ;;
    *) status=1 ;;
    esac
    echo "   ($((SECONDS - start)) s)"
}
# The checks that need no build run beside the others, their output comes last (#400).
fmt_log=$(mktemp)
{
    step cargo fmt --all --check
    step cargo fmt --check --manifest-path fuzz/Cargo.toml
    step python3 scripts/provenance.py headers
    step bash scripts/names.sh
    step bash scripts/release-guard.sh
    [ $status = 0 ] && [ $infra = 1 ] && exit 75
    exit $status
} >"$fmt_log" 2>&1 &
fmt=$!
# Every publishable crate packages against crates.io (no unpublished dependency); seconds.
step bash scripts/package-check.sh
step cargo xtask codegen --check
step cargo xtask egg --check
step cargo xtask golden check
# The tests of ci.yml that compare committed generated files with their source (#7526): the ABI
# snapshots and include/soulshale.h, and the SDK's event views. Two small crates, a few seconds.
step cargo test --locked -q -p soulshale-abi --lib
step cargo test --locked -q -p soulshale-plugin --test generated
# Clippy with the clean-code rules (#502), over the packages the change can affect.
if [ -n "${QUICK_CHECK_BASE:-}" ]; then
    step cargo xtask lints --since "$QUICK_CHECK_BASE"
else
    step cargo xtask lints
fi
wait "$fmt"
case $? in
0) ;;
75) infra=1 ;;
76) exit 76 ;;
*) status=1 ;;
esac
cat "$fmt_log"
rm -f "$fmt_log"
# Check failures come first; a run that failed only through the infrastructure exits with 75.
if [ $infra = 1 ]; then
    echo "!! quick check: some steps failed through the infrastructure (see the !! lines above), not through the code"
    [ $status = 0 ] && exit 75
fi
exit $status
