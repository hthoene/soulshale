#!/usr/bin/env python3
"""Records the run profile a release binary is optimised with (docs/development.md, "Run profile").

usage: run-profile.py <output.profdata> [--target <triple>[.<glibc>]] [--features <list>] [--zig]

Builds the server instrumented (rustc `-Cprofile-generate`, without link-time optimisation: the
counters are the same and the build is much shorter) and the load bot for <target> (default: this
machine's), which must run here. Then the server does a mix of what players make it do, on fixed
seeds, in a folder of its own that is deleted afterwards:

  world  new worlds, pregeneration of all three dimensions, saving, the start of the saved world,
         synchronous loading, stopping
  play   bots that join, walk, fly, build and fight, animals, monsters at night, items, redstone

The release build then takes the profile with `-Cprofile-use=<absolute path>`, for the same target,
features, crate version and compiler: other functions are not found in it and are compiled as
without one. A profile only steers inlining and the layout of the code, never what it does. Works on
Linux, macOS and Windows with Python 3 and `rustup component add llvm-tools`. Fails when a run
fails or records nothing.
"""
import argparse
import os
import queue
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
LIMIT = 600  # Most seconds of one wait: an instrumented server is several times slower.


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Server:
    """The instrumented server in `folder`, driven through its console."""

    def __init__(self, program, folder, seed, raw):
        self.program, self.folder, self.raw, self.port = program, folder, raw, free_port()
        folder.mkdir(exist_ok=True)
        (folder / "eula.txt").write_text("eula=true\n")
        (folder / "server.properties").write_text(
            f"server-ip=127.0.0.1\nserver-port={self.port}\nonline-mode=false\nlevel-seed={seed}\n"
            "enforce-secure-profile=false\nallow-flight=true\nspawn-protection=0\nmax-players=200\n"
            "view-distance=10\nsimulation-distance=8\ndifficulty=normal\nmax-tick-time=-1\n"
            "pause-when-empty-seconds=-1\n")

    def __enter__(self):
        env = dict(os.environ, LLVM_PROFILE_FILE=str(self.raw / "%p-%m.profraw"),
                   SOULSHALE_EULA="true", SOULSHALE_COLOR="never", SOULSHALE_UPDATES__CHECK="false")
        self.p = subprocess.Popen([str(self.program)], cwd=self.folder, env=env, text=True, bufsize=1,
                                  errors="replace", stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=subprocess.STDOUT)
        self.lines, self.tail = queue.Queue(), []
        threading.Thread(target=self._read, daemon=True).start()
        try:
            self.wait(r"Done \(")
        except BaseException:
            self.p.kill()
            raise
        return self

    def _read(self):
        for line in self.p.stdout:
            self.tail = self.tail[-60:] + [line.rstrip()]
            self.lines.put(line)
        self.lines.put(None)

    def say(self, *commands):
        self.p.stdin.write("".join(c + "\n" for c in commands))
        self.p.stdin.flush()

    def wait(self, pattern, seconds=LIMIT):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            try:
                line = self.lines.get(timeout=1)
            except queue.Empty:
                continue
            if line is None:
                raise RuntimeError(f"the server ended (exit code {self.p.wait()}) before {pattern!r}")
            if re.search(pattern, line):
                return
        raise RuntimeError(f"no {pattern!r} within {seconds} s")

    def settled(self):
        """Every command given so far has run."""
        self.say("say run-profile: settled")
        self.wait("run-profile: settled")

    def pregen(self, world, x, z, radius):
        self.say(f"soulshale pregen start {world} center {x} {z} radius {radius} shape square")
        self.wait("pregen confirm within")
        self.say("soulshale pregen confirm")
        self.wait(r"Pregeneration of .* finished")

    def __exit__(self, kind, *_):
        """A clean stop: the profile is written when the process ends."""
        try:
            if kind is None:
                self.say("stop")
                code = self.p.wait(LIMIT)
                if code:
                    raise RuntimeError(f"the server ended with exit code {code}")
        finally:
            self.p.kill()
            if kind is not None:
                print("\n".join(self.tail), file=sys.stderr)


class Bots:
    def __init__(self, program, port, count, seed):
        self.p = subprocess.Popen(
            [str(program), "--host", "127.0.0.1", "--port", str(port), "--view-distance", "10", "--movement",
             "random", "--radius", "120", "--seed", str(seed), "--join-rate", "5", "--chat-interval", "5"],
            stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, text=True,
            # Instrumented too, for the shared crates; its counts are not wanted.
            env=dict(os.environ, LLVM_PROFILE_FILE=os.devnull))
        self.say(f"target {count}")

    def say(self, text):
        self.p.stdin.write(text + "\n")
        self.p.stdin.flush()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        try:
            self.say("quit")
            self.p.wait(20)
        except (OSError, subprocess.TimeoutExpired):
            self.p.kill()


def world(program, _, folder, raw):
    with Server(program, folder, 4815162342, raw) as s:
        s.pregen("minecraft:overworld", 0, 0, 320)
        s.pregen("minecraft:overworld", -200000, 150000, 320)
        s.pregen("minecraft:the_nether", 0, 0, 160)
        s.pregen("minecraft:the_end", 1500, 0, 128)
        s.say("save-all flush")
        s.settled()
    with Server(program, folder, 4815162342, raw) as s:
        # Chunks from the disk, then new ones.
        s.say(*(f"forceload add {x} {z} {x + 255} {z + 255}" for x, z in ((-256, -256), (0, 0), (50000, 50000))))
        s.settled()
        s.say("forceload remove all", "save-all flush")
        s.settled()


def play(program, loadbot, folder, raw):
    animals, monsters = ("cow", "sheep", "pig", "chicken"), ("zombie", "skeleton", "creeper", "spider", "slime")
    with Server(program, folder, -7061980, raw) as s:
        s.pregen("minecraft:overworld", 0, 0, 256)
        s.say("time set midnight")
        with Bots(loadbot, s.port, 40, 11) as bots:
            time.sleep(20)
            s.say("gamerule keep_inventory true", "effect give @a minecraft:resistance infinite 3 true",
                  "give @a minecraft:dirt 64")
            for i in range(400):
                x, z = i % 20 * 8 - 80, i // 20 * 8 - 80
                kinds = monsters if i % 2 else animals
                s.say(f"execute positioned {x} 0 {z} positioned over motion_blocking run "
                      f"summon minecraft:{kinds[i // 2 % len(kinds)]} ~ ~ ~")
            # A clock of repeaters and dust, hoppers and items on a platform.
            s.say("fill -8 200 -8 24 200 24 minecraft:stone")
            for z in range(0, 20, 4):
                s.say(f"setblock 0 201 {z} minecraft:redstone_block",
                      f"setblock 1 201 {z} minecraft:observer[facing=east]",
                      f"setblock 2 201 {z} minecraft:observer[facing=west]",
                      f"fill 3 201 {z} 12 201 {z} minecraft:redstone_wire",
                      f"setblock 13 201 {z} minecraft:redstone_lamp",
                      f"setblock 16 201 {z} minecraft:hopper[facing=south]",
                      f"setblock 16 202 {z} minecraft:hopper",
                      f'summon minecraft:item 16.5 204 {z}.5 {{Item:{{id:"minecraft:cobblestone",count:64}}}}')
            for movement, seconds in (("random", 25), ("survival", 25), ("mix", 25), ("straight:elytra", 15)):
                bots.say(f"movement {movement}")
                time.sleep(seconds)
                s.settled()
        s.say("save-all flush")
        s.settled()


def output_of(*command):
    return subprocess.run(command, check=True, text=True, stdout=subprocess.PIPE).stdout


def build(package, args, target, features):
    """Builds <package> instrumented and returns its program."""
    variable = f"CARGO_TARGET_{target.upper().replace('-', '_')}_RUSTFLAGS"
    env = dict(os.environ)
    # Added to the target's own flags; RUSTFLAGS would replace them.
    env[variable] = " ".join([env.get(variable, ""), "-Cprofile-generate -Clto=off -Clinker-plugin-lto=no"]).strip()
    subprocess.run(["cargo", "zigbuild" if args.zig else "build", "--release", "--locked", "-p", package,
                    "--target", args.target or target, "--target-dir", str(ROOT / "target/run-profile"), *features],
                   check=True, cwd=ROOT, env=env)
    exe = ".exe" if os.name == "nt" else ""
    return ROOT / "target/run-profile" / target / "release" / (package + exe)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("output", type=Path)
    ap.add_argument("--target")
    ap.add_argument("--features")
    ap.add_argument("--zig", action="store_true", help="build with cargo-zigbuild")
    args = ap.parse_args()
    began = time.monotonic()
    sysroot = Path(output_of("rustc", "--print", "sysroot").strip())
    host = re.search(r"^host: (.+)$", output_of("rustc", "-vV"), re.M).group(1)
    profdata = sysroot / "lib/rustlib" / host / "bin" / ("llvm-profdata" + (".exe" if os.name == "nt" else ""))
    if not profdata.exists():
        raise RuntimeError("llvm-profdata is missing: rustup component add llvm-tools")
    # A glibc version for cargo-zigbuild (x86_64-unknown-linux-gnu.2.28) is no part of the triple.
    target = (args.target or host).split(".")[0]
    server = build("soulshale", args, target, ["--features", args.features] if args.features else [])
    loadbot = build("loadbot", args, target, [])
    print(f"instrumented build: {time.monotonic() - began:.0f} s", flush=True)
    with tempfile.TemporaryDirectory(prefix="run-profile-", ignore_cleanup_errors=True) as root:
        tmp, cache = Path(root), None
        raw = tmp / "raw"
        raw.mkdir()
        for part in (world, play):
            began, folder = time.monotonic(), tmp / part.__name__
            folder.mkdir()
            if cache:
                # Minecraft's data, fetched by the first start.
                shutil.copytree(cache, folder / "cache")
            part(server, loadbot, folder, raw / part.__name__)
            if not list((raw / part.__name__).glob("*.profraw")):
                raise RuntimeError(f"{part.__name__}: no profile was written")
            cache = folder / "cache"
            print(f"{part.__name__}: {time.monotonic() - began:.0f} s", flush=True)
        output = args.output.resolve()
        output.parent.mkdir(parents=True, exist_ok=True)
        subprocess.run([str(profdata), "merge", "-o", str(output), *map(str, sorted(raw.rglob("*.profraw")))], check=True)
        # Fails on a profile the compiler could not read, and tells in the log what it holds.
        subprocess.run([str(profdata), "show", str(output)], check=True)
    print(f"{output}: {output.stat().st_size / 1e6:.1f} MB")


if __name__ == "__main__":
    try:
        main()
    except (RuntimeError, OSError, subprocess.SubprocessError) as e:
        sys.exit(f"run-profile: {e}")
