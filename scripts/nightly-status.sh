#!/usr/bin/env bash
# Usage: scripts/nightly-status.sh
#
# The latest result of every unattended test run in one report, so that a red nightly or a new
# finding reaches the team without anyone looking at a job summary or a test server. Exits 1
# when anything is red: a failed job or step, a run that died, did not run or is too old, a
# source that cannot be read, or a finding that is not registered with owner and cause. Exits 0
# only when every source is green. Read-only: it changes nothing, here or on the servers.
# Run it once a day after the nightlies, from a scheduler that reports a non-zero exit.
#
# Sources and what counts as red:
# 1. GitHub nightly (.github/workflows/nightly.yml, gh): the newest finished run fails or is
#    older than the age limit; its failed jobs are listed.
# 2. Heavy nightly (scripts/testserver/nightly.sh on $NIGHTLY_STATUS_HEAVY): a step that failed,
#    hit its time limit or was skipped (a test that does not run finds nothing), a run that ended
#    without its "Finished" line (killed, out of memory), a run older than the age limit, and the
#    divergences its parity steps list as unregistered.
# 3. Session replays (scripts/testserver/replay-worker.sh on the same host): a replayed recording
#    whose divergence name (session_<signature>, as parity_fuzz names its repros) has no entry in
#    crates/soulshale-test/scenarios/divergences/, a recording whose replay failed (aborted,
#    rejected by Vanilla) without an entry in scripts/testserver/replays-known.txt, and a worker
#    run that failed. Recordings with only Bedrock players are not compared and not counted.
# 4. Benchmark series (soulshale-bench-auto on $NIGHTLY_STATUS_BENCH): the publish gate's
#    findings of the newest run (scripts/bench/publish-nightly.sh) unless it was published, a
#    finished run that was not gated within a day, a dev commit that does not build, no finished
#    run within $NIGHTLY_STATUS_BENCH_HOURS hours.
# 5. Bot arena (on $NIGHTLY_STATUS_ARENA): any file in its findings directory.
#
# The registries come from origin/dev (fetched first). Hosts are ssh host names of the local
# ssh configuration: NIGHTLY_STATUS_HEAVY (default soulshale-test2), NIGHTLY_STATUS_BENCH
# (default soulshale-minipc), NIGHTLY_STATUS_ARENA (default soulshale-test). Age limit
# NIGHTLY_STATUS_MAX_AGE_HOURS (default 36: GitHub starts scheduled runs late).
set -uo pipefail
cd "$(dirname "$0")/.." || exit 2

heavy=${NIGHTLY_STATUS_HEAVY:-soulshale-test2}
bench=${NIGHTLY_STATUS_BENCH:-soulshale-minipc}
arena=${NIGHTLY_STATUS_ARENA:-soulshale-test}
max_age=${NIGHTLY_STATUS_MAX_AGE_HOURS:-36}
bench_age=${NIGHTLY_STATUS_BENCH_HOURS:-54}
repo=$(git remote get-url origin | sed -E 's#(\.git)?$##; s#^.*github\.com[:/]##')
reds=0

# red <source> <text>: one red line; the run exits 1.
red() {
    echo "RED   $1: $2"
    reds=$((reds + 1))
}
ok() { echo "ok    $1: $2"; }
# remote <host> <program> [interpreter]: runs a read-only program on a host over ssh.
remote() {
    ssh -o BatchMode=yes -o ConnectTimeout=20 "$1" "${3:-bash} -s" <<< "$2"
}
hours_since() { echo $((($(date +%s) - $1) / 3600)); }

git fetch -q origin dev 2> /dev/null || echo "note: cannot fetch dev, using the local origin/dev"

# --- 1. GitHub nightly -----------------------------------------------------------------------
gh_nightly() {
    local run id conclusion created url
    run=$(gh run list -R "$repo" --workflow nightly.yml --status completed -L 1 \
        --json databaseId,conclusion,createdAt,url \
        --jq '.[0] | [.databaseId, .conclusion, .createdAt, .url] | @tsv' 2>&1) ||
        { red github "cannot read the nightly runs: $run"; return; }
    [ -n "$run" ] || { red github "no finished nightly run"; return; }
    IFS=$'\t' read -r id conclusion created url <<< "$run"
    local age
    age=$(hours_since "$(date -d "$created" +%s)")
    [ "$age" -le "$max_age" ] || red github "the newest nightly run started ${age} h ago ($url)"
    if [ "$conclusion" = success ]; then
        ok github "nightly passed, ${age} h ago ($url)"
        return
    fi
    red github "nightly $conclusion, ${age} h ago ($url)"
    gh run view -R "$repo" "$id" --json jobs \
        --jq '.jobs[] | select(.conclusion != "success" and .conclusion != "skipped")
              | "        job \(.name): \(.conclusion) \(.url)"' 2>&1
}

# --- 2. Heavy nightly ------------------------------------------------------------------------
# Prints the newest finished run (or the newest one when it is not running any more): its
# directory, its modification time, whether the service runs and its result, then its summary.
# shellcheck disable=SC2016
heavy_probe='
state=/var/lib/soulshale-nightly
runs=$(ls -1d "$state"/2*/ 2> /dev/null | sort)
active=$(systemctl is-active soulshale-nightly.service)
dir=$(tail -n 1 <<< "$runs")
if [ "$active" = active ] || [ "$active" = activating ]; then
    dir=$(tail -n 2 <<< "$runs" | head -n 1)
fi
[ -n "$dir" ] || exit 3
echo "${dir%/} $(stat -c %Y "$dir") $active $(systemctl show -P Result soulshale-nightly.service)"
cat "$dir/summary.md" 2> /dev/null
'
heavy_nightly() {
    local out head dir mtime active result age
    out=$(remote "$heavy" "$heavy_probe" 2>&1) || { red heavy "cannot read the heavy nightly: $out"; return; }
    head=$(head -n 1 <<< "$out")
    read -r dir mtime active result <<< "$head"
    dir=${dir##*/}
    age=$(hours_since "$mtime")
    local before=$reds
    [ "$age" -le "$max_age" ] || red heavy "the newest heavy nightly run ($dir) is ${age} h old"
    if ! grep -q '^Finished ' <<< "$out"; then
        red heavy "run $dir ended without finishing (service: $active, result $result): killed or out of memory; the steps after the last one below did not run"
    fi
    local steps
    steps=$(grep -E '^\| [a-z0-9-]+ \| ' <<< "$out" | awk -F' [|] ' '$1 != "| step" && $2 != "ok" { print $1 ": " $2 }' | sed 's/^| //')
    while IFS= read -r line; do
        [ -n "$line" ] && red heavy "run $dir, step $line"
    done <<< "$steps"
    # The parity steps head each divergence without an entry in scenarios/divergences/ so.
    while IFS= read -r line; do
        [ -n "$line" ] && red heavy "run $dir: unregistered divergence ${line#\#\# }"
    done <<< "$(grep -E '^## .* \(unregistered\)$' <<< "$out")"
    [ "$before" = "$reds" ] && ok heavy "run $dir: every step ok"
}

# --- 3. Session replays ----------------------------------------------------------------------
# One line per recording that is not "replays equal": DIV <session> <divergence names...>, or
# FAIL <session> <verdict>; then the worker service's result.
replay_probe='
import glob, json, os, re, subprocess
def slug(s):
    s = re.sub(r"_+", "_", "".join(c.lower() if c.isascii() and c.isalnum() else "_" for c in s))
    return s.strip("_")[:48]
for p in sorted(glob.glob("/opt/soulshale-work/recordings/state/results/*.json")):
    try:
        r = json.load(open(p))
    except (OSError, ValueError):
        print("FAIL", os.path.basename(p), "unreadable result file")
        continue
    v = (r.get("verdict") or "").replace("\n", " ")
    if v.startswith("replays equal") or v.startswith("not replayed: only Bedrock"):
        continue
    names = sorted({"session_" + slug(x.get("signature") or "") for x in r.get("results", [])
                    if x.get("result") in ("diverges", "soulshale-error") and x.get("resyncs") == 0})
    if names:
        print("DIV", r["session"], *names)
    else:
        print("FAIL", r["session"], v[:160])
res = subprocess.run(["systemctl", "show", "-P", "Result", "soulshale-replay-worker.service"],
                     capture_output=True, text=True).stdout.strip()
print("WORKER", res)
'
replays() {
    local out registered known
    out=$(remote "$heavy" "$replay_probe" python3 2>&1) || { red replays "cannot read the replay results: $out"; return; }
    registered=$(git ls-tree --name-only origin/dev crates/soulshale-test/scenarios/divergences/ |
        sed -n 's#.*/\(.*\)\.toml$#\1#p')
    known=$(git show origin/dev:scripts/testserver/replays-known.txt 2> /dev/null |
        sed -n 's/^\([0-9][0-9_-]*\) .*/\1/p')
    local before=$reds diverging=0 kind session rest name
    # Unregistered divergence name -> its recordings, one red line per name.
    local -A unregistered=()
    while read -r kind session rest; do
        case $kind in
            DIV)
                diverging=$((diverging + 1))
                for name in $rest; do
                    grep -qxF "$name" <<< "$registered" ||
                        unregistered[$name]+=" $session"
                done
                ;;
            FAIL)
                grep -qxF "${session##*/}" <<< "$known" ||
                    red replays "$session: $rest (not in scripts/testserver/replays-known.txt)"
                ;;
            WORKER)
                [ "$session" = success ] || red replays "the last replay worker run failed ($session)"
                ;;
        esac
    done <<< "$out"
    local sessions
    for name in $(printf '%s\n' "${!unregistered[@]}" | sort); do
        read -ra sessions <<< "${unregistered[$name]}"
        red replays "$name (not in scenarios/divergences/): ${#sessions[@]} recording(s), newest ${sessions[-1]}"
    done
    [ "$before" = "$reds" ] && ok replays "$diverging diverging recording(s), every divergence registered"
}

# --- 4. Benchmark series ---------------------------------------------------------------------
# shellcheck disable=SC2016
bench_probe='
state=/var/lib/soulshale-bench-auto
run=$(readlink -f /opt/soulshale/bench/auto/latest) || exit 3
echo "${run##*/} $(cat "$state/last-finished" 2> /dev/null || echo 0) $(cut -c1-12 "$state/failed-code" 2> /dev/null)"
cat "$run/gate.txt" 2> /dev/null
'
bench_series() {
    local out id finished unbuildable age
    out=$(remote "$bench" "$bench_probe" 2>&1) || { red bench "cannot read the benchmark series: $out"; return; }
    read -r id finished unbuildable <<< "$(head -n 1 <<< "$out")"
    age=$(hours_since "$finished")
    local before=$reds
    [ -z "$unbuildable" ] || red bench "dev $unbuildable does not build on the benchmark machine"
    [ "$age" -le "$bench_age" ] || red bench "no finished benchmark run for ${age} h (newest $id)"
    if [ "$(wc -l <<< "$out")" -le 1 ]; then
        [ "$age" -le 24 ] || red bench "run $id finished ${age} h ago and was never gated (scripts/bench/publish-nightly.sh)"
    elif grep -q 'not normal' <<< "$out" && ! grep -qE '^(published|forced by hand)' <<< "$out"; then
        red bench "run $id did not pass the publish gate and is not published:"
        grep -E '^- ' <<< "$out" | sed 's/^/        /'
    fi
    [ "$before" = "$reds" ] && ok bench "run $id: gate passed, finished ${age} h ago"
}

# --- 5. Bot arena ----------------------------------------------------------------------------
arena_probe='find /var/lib/soulbot-arena/findings -type f 2> /dev/null | sort; test -d /var/lib/soulbot-arena'
bot_arena() {
    local out
    out=$(remote "$arena" "$arena_probe" 2>&1) || { red arena "cannot read the arena findings: $out"; return; }
    if [ -n "$out" ]; then
        red arena "$(wc -l <<< "$out") finding file(s):"
        # shellcheck disable=SC2001
        sed 's/^/        /' <<< "$out"
    else
        ok arena "no findings"
    fi
}

echo "Nightly status, $(date -u '+%Y-%m-%d %H:%M UTC')"
gh_nightly
heavy_nightly
replays
bench_series
bot_arena
if [ "$reds" = 0 ]; then
    echo "GREEN: every nightly source passed"
    exit 0
fi
echo "RED: $reds finding(s) above"
exit 1
