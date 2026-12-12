#!/usr/bin/env bash
# Usage: soulshale-signal [--file <path>]... <severity> <category> <source> <dedupe key> <title> [<text> | -]
#
# Sends one finding of an unattended run (a red nightly, a crash, a failed deploy) to the
# team's signal inbox, so that it reaches someone without anyone looking at a log. severity is
# info, warn or error; findings with the same dedupe key are counted on the open signal instead
# of opening a new one, so keep the key stable for the same finding (no times, no run ids unless
# every run is a finding of its own). The text is Markdown; "-" reads it from stdin. Up to 10
# files (logs, summaries) are attached.
#
# The inbox address and key come from $SOULSHALE_SIGNAL_ENV (default /etc/soulshale/signal.env,
# root only, mode 600: PLAINBOARD_SIGNAL_URL and PLAINBOARD_SIGNAL_KEY). Without that file it
# sends nothing and says nothing. Sending never fails the caller and never hangs it: exit status
# 0 always, at most three tries of 10 s each. Installed as /usr/local/bin/soulshale-signal by
# scripts/testserver/provision.sh and provision-test2.sh.
set -uo pipefail

files=()
while [ "${1:-}" = --file ]; do
    [ -f "${2:-}" ] && [ "${#files[@]}" -lt 10 ] && files+=("$2")
    shift 2 || exit 0
done
[ $# -ge 5 ] || { echo "usage: soulshale-signal [--file <path>]... <severity> <category> <source> <dedupe key> <title> [<text> | -]" >&2; exit 0; }
severity=$1 category=$2 source=$3 key=$4 title=$5 text=${6:-}
[ "$text" = - ] && text=$(head -c 60000)

env_file=${SOULSHALE_SIGNAL_ENV:-/etc/soulshale/signal.env}
[ -r "$env_file" ] || exit 0
# shellcheck disable=SC1090
url=$(set -a; . "$env_file" > /dev/null 2>&1; printf '%s' "${PLAINBOARD_SIGNAL_URL:-}")
token=$(set -a; . "$env_file" > /dev/null 2>&1; printf '%s' "${PLAINBOARD_SIGNAL_KEY:-}")
[ -n "$url" ] && [ -n "$token" ] || exit 0

args=(--form-string "title=${title:0:200}" --form-string "text=${text:0:60000}"
    --form-string "severity=$severity" --form-string "category=$category"
    --form-string "source=$source" --form-string "dedupe_key=${key:0:200}")
for f in "${files[@]}"; do
    args+=(-F "files=@$f;filename=$(basename "$f")")
done
# The key goes in a header read from a file descriptor: it is in no command line and no log.
# curl's own messages are dropped: they would name the inbox's host.
code=$(curl -s --max-time 10 --retry 2 --retry-delay 5 -o /dev/null -w '%{http_code}' \
    -H @<(printf 'Authorization: Bearer %s\n' "$token") "${args[@]}" --url "$url" 2> /dev/null)
case $code in
    2??) ;;
    *) echo "soulshale-signal: not sent (HTTP ${code:-000}): $title" >&2 ;;
esac
exit 0
