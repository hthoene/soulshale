# Hosts that only allow a jar

Many Minecraft hosts only let you pick or upload a server jar and start it with
`java -jar <file>.jar nogui`. For them every release also has
`soulshale-<version>-mc<minecraft>.jar`: upload it as the server jar (rename it, for example to
`server.jar`, if the panel asks for that name) and start the server as usual.

The jar holds the Soulshale program of every system (Linux x86-64 and ARM64, Windows, macOS) and
a small starter. On the first start it unpacks the program for the machine it runs on into
`.soulshale/bin/<version>/` of the server folder, checks it against its SHA-256 and starts it in
the server folder with the jar's arguments (`nogui` is left out: Soulshale has no window). Later
starts use the unpacked program; a jar of another release unpacks its own and removes the old
one. The console works as with the program itself: commands and the panel's `stop` reach the
server, and stopping the Java process (SIGTERM, Ctrl-C) stops the server cleanly, saving the
worlds. The Java process ends with the server's exit code.

Things to know:

- **Memory:** the server is a native program next to the Java process, not inside it. Java only
  needs a few dozen MiB, so `-Xmx`/`-Xms` settings of the panel do not limit the server. Soulshale
  sizes itself from the container's limits (CPU quota, memory limit) as without the jar.
- **Any Java works** for the start (Java 8 or newer). Paper and Spigot plugins run on the Bukkit
  layer inside the server, which needs a newer Java: when the Java that starts the jar is new
  enough, the layer uses it and nothing is downloaded (the console says so). Otherwise the server
  downloads a Java runtime into `plugins/bukkit/runtime/` (`plugins.bukkit.auto-setup`); on a
  host that blocks downloads, choose a newer Java in the panel instead. Which Java the layer
  needs comes with the layer release, see [plugins](plugins.md).
- **The host must allow running programs** in the server folder. If it does not (a folder
  mounted `noexec`), the jar says so and stops; Soulshale cannot run there.
- **Updates:** upload the jar of the new release. `updates.auto-update` also works under the jar
  (see [updating](updating.md)): it updates the unpacked program until the next jar of another
  release is started.
