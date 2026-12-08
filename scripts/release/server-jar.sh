#!/usr/bin/env bash
# Builds the server jar for hosts that only start jars (`java -jar <jar> nogui`): the launcher of
# tools/jar-launcher (Java 8 bytecode, so it starts on every Java a host offers) with the programs
# of every platform's release archive (Windows already code-signed), their SHA-256 in
# soulshale/release.txt, the Bukkit layer pin (its `java` line is the Java the layer needs),
# LICENSE, NOTICE and each platform's THIRD-PARTY-LICENSES. On Linux x86_64 the jar is started
# once (`version`) as a smoke test. Needs a JDK of Java 19 or newer (javac, jar --date), unzip.
#
#   scripts/release/server-jar.sh <dist dir>
#
# Reads <dist dir>/soulshale-<version>-mc<minecraft>-<os>-<arch>.<tar.xz|zip> and writes
# <dist dir>/soulshale-<version>-mc<minecraft>.jar.
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
dist="$(cd "$1" && pwd)"
platforms=(linux-x86_64 linux-aarch64 windows-x86_64 macos-aarch64 macos-x86_64)

version="" mc="" name=""
eval "$("$root/scripts/release/meta.sh")"
jdk="${JAVA_HOME:+$JAVA_HOME/bin/}"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
classes="$stage/classes" files="$stage/files"
mkdir -p "$classes" "$files/soulshale" "$stage/unpack"

# shellcheck disable=SC2046 # the source files hold no spaces
"${jdk}javac" --release 8 -encoding UTF-8 -Xlint:all,-options -Werror -d "$classes" \
    $(find "$root/tools/jar-launcher/src" -name '*.java')

list="$files/soulshale/release.txt"
{
    echo "# The programs of every platform with their SHA-256 (scripts/release/server-jar.sh)."
    echo "release $version-mc$mc"
} >"$list"
for platform in "${platforms[@]}"; do
    archive="$dist/$name-$platform.tar.xz"
    [[ "$platform" == windows-* ]] && archive="$dist/$name-$platform.zip"
    [[ -f "$archive" ]] || { echo "missing $archive" >&2; exit 1; }
    unpack="$stage/unpack/$platform"
    mkdir -p "$unpack" "$files/soulshale/$platform"
    if [[ "$archive" == *.zip ]]; then
        unzip -q "$archive" -d "$unpack"
    else
        tar -C "$unpack" -xJf "$archive"
    fi
    for file in "$unpack/$name-$platform"/*; do
        base="$(basename "$file")"
        case "$base" in
            LICENSE | NOTICE | README.txt) continue ;;
            THIRD-PARTY-LICENSES) ;;
            *) echo "$platform $(sha256sum "$file" | cut -d' ' -f1) $base" >>"$list" ;;
        esac
        cp "$file" "$files/soulshale/$platform/$base"
    done
done
cp "$root/crates/soulshale-server/bukkit-layer.txt" "$files/soulshale/"
grep -qE '^java [0-9]+$' "$files/soulshale/bukkit-layer.txt" \
    || { echo "bukkit-layer.txt has no line java <release>" >&2; exit 1; }
cp "$root/LICENSE" "$root/NOTICE" "$files/"

out="$dist/$name.jar"
rm -f "$out"
# The commit's time on every entry: the same sources give the same jar.
"${jdk}jar" --create --file "$out" --main-class dev.soulshale.launcher.Launcher \
    --date "$(git -C "$root" log -1 --format=%cI)" -C "$classes" . -C "$files" .
unzip -tq "$out" >/dev/null

if [[ "$(uname -s)-$(uname -m)" == Linux-x86_64 ]]; then
    smoke="$stage/smoke"
    mkdir -p "$smoke"
    said="$(cd "$smoke" && "${jdk}java" -jar "$out" version nogui)"
    grep -q "^Soulshale $version " <<<"$said" || { echo "the jar said: $said" >&2; exit 1; }
    echo "smoke test: $said"
fi
ls -l "$out"
