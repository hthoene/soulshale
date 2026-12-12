"""Starts soulshale.exe in a server folder, creates plot worlds with `/plotsquared setup` on its
console, generates chunks in them, creates a world of the reentrancy test plugin when its jar
is in plugins/ and stops the server. Fails (exit code 1) when the server ends on its own, a
world does not load, a JVM crash report appears or the stop does not end the process cleanly.

Usage: plot-worlds.py <exe> <server folder> <run name>
       plot-worlds.py <exe> <server folder> --warm   (first start: runtime and class cache)"""
import pathlib
import subprocess
import sys
import time

exe, srv, name = sys.argv[1], pathlib.Path(sys.argv[2]), sys.argv[3]
warm = name == "--warm"
console_file = srv / ("warm.txt" if warm else f"console-{name}.txt")
out = open(console_file, "wb")
server = subprocess.Popen([exe], cwd=srv, stdin=subprocess.PIPE, stdout=out, stderr=subprocess.STDOUT)
problems = []


def console():
    return console_file.read_text("utf-8", "replace")


def wait(text, secs):
    end = time.time() + secs
    while time.time() < end:
        if text in console():
            return True
        if server.poll() is not None:
            return False
        time.sleep(1)
    return False


def send(command, pause=2.0):
    if server.poll() is not None:
        return
    print(">", command, flush=True)
    try:
        server.stdin.write((command + "\n").encode())
        server.stdin.flush()
    except OSError as e:
        print("console:", e, flush=True)
    time.sleep(pause)


def setup(world):
    """The answers of the plot world dialogue for a plot world named `world`."""
    answers = ["", "PlotSquared", "normal", "62", "42", "stone", "true", "grass_block",
               "stone_slab", "sandstone_slab", "7", "62", "quartz_block", "stone", "62", "true",
               "false", world]
    return ["plotsquared setup " + a if a else "plotsquared setup" for a in answers]


if not wait("Done (", 900):
    problems.append("the server did not start")
elif warm:
    if not wait("class cache written", 600):
        problems.append("the JVM class cache was not written")
else:
    for i in range(1, 5):
        world = f"Plots{name}x{i}"
        for command in setup(world):
            send(command)
        if not wait("Loaded world " + world, 120):
            problems.append(f"world {world} did not load")
            break
        # Chunks of the plugin generator, generated on the world's threads.
        send(f"execute in minecraft:{world.lower()} run forceload add -160 -160 160 160", 30)
    if not problems and (srv / "plugins" / "Reentrancy.jar").exists():
        # Its generator calls back into the server from the compute threads while the world
        # is created: a deadlock or a crash fails the run.
        world = f"Reentrant{name}"
        send(f"reentrancy create {world}", 0)
        if not wait(f"reentrancy create {world}: loaded", 180):
            problems.append(f"world {world} of the reentrancy test did not load")
        else:
            send(f"reentrancy check {world}", 0)
            expected = [f"reentrancy check {world}: blocks: GRASS_BLOCK DIRT STONE BEDROCK cave AIR",
                        f"reentrancy check {world}: set up once: 1"]
            if not all(wait(line, 120) for line in expected):
                problems.append(f"world {world} of the reentrancy test is not as its generator made it")
    time.sleep(10)

if server.poll() is None:
    send("stop", 1)
    try:
        server.wait(180)
    except subprocess.TimeoutExpired:
        server.kill()
        problems.append("the server did not stop within 180 s")
code = server.wait()
out.close()
if code != 0:
    problems.append(f"exit code {code} (0x{code & 0xFFFFFFFF:08X})")
reports = sorted(p.name for p in srv.rglob("hs_err_pid*.log"))
if reports:
    problems.append("JVM crash reports: " + ", ".join(reports))

print("---- console tail ----")
print("\n".join(console().splitlines()[-60:]))
if problems:
    print(f"FAILED ({name}): " + "; ".join(problems), flush=True)
    sys.exit(1)
print(f"passed ({name})", flush=True)
