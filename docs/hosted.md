# Hosted mode and the control socket

Hosted mode is for servers that a hosting agent runs for somebody without file access, where
the server must behave like Vanilla (for example to compare recorded sessions with Vanilla).
The agent starts the server with both switches:

```sh
soulshale run --hosted --control-socket /run/soulshale/my-server.sock
```

`SOULSHALE_HOSTED=true` and `SOULSHALE_CONTROL_SOCKET=<path>` do the same. The control socket
also works without hosted mode, for any panel on a Unix system.

## What hosted mode locks

The locks are applied on top of `server.properties`, `soulshale.toml` and the environment
variables at every start and every `reload config`, so neither a changed file nor a command
lifts them:

| What | Value |
|---|---|
| `profile` | `vanilla` |
| `plugins.enabled`, `commands.bukkit-commands` | `false`: no native plugins, no Bukkit or WASM layer |
| `bedrock.enabled`, `tunnel.enabled`, `voice.enabled` | `false` |
| `multiversion.versions` | `"none"`: only clients of the server's version |
| `proxy.velocity-secret`, `proxy.bungeecord`, `proxy.bungeeguard-tokens` | off |
| `updates.auto-update` | `false` (the agent installs versions) |
| `debug.session-recording` | `true`; `session-checkpoint-minutes` 0 becomes 10. `session-recording-dir` is the agent's (an absolute path may lie outside the server folder) |
| `performance.sleep.after` | 600 seconds: empty servers sleep after 10 minutes |
| `storage.world-format` | `"anvil"`: the world on disk is Vanilla's format |
| `backup.format` | `"zip"`: every backup is one zip archive of the world folder |
| `online-mode`, `enforce-secure-profile`, `accepts-transfers` | `true` |
| `max-players` | at most 15 |
| `pause-when-empty-seconds` | 0 or less becomes 60 (sleeping needs a paused server) |
| `enable-rcon`, `enable-query`, `enable-jmx-monitoring` | `false`; `status-heartbeat-interval` 0 |
| `log-ips` | `false` |
| `resource-pack`, `resource-pack-sha1`, `require-resource-pack` | empty, `false` |

The console and `logs/latest.log` are plain text without colours, and every IP address in them
is replaced by `<ip hidden>`.

## Commands

One policy holds for the console, the control socket and players in game (operators,
command blocks and functions too). These commands are refused:

| Command | Why |
|---|---|
| `stop` | the panel's Stop button stops the server |
| `save-off`, `save-on` | backups and moves rely on saving |
| `debug`, `jfr`, `perf` | profiling files nobody can read |
| `publish` | not available |
| `plugins`, `pl` | no plugins |
| `/soulshale` (`/soul`) subcommands other than `help`, `version`, `status`, `tps`, `mspt`, `ping` and `session` | they change the world or the players past Vanilla (`vanish`, `fork`, `rollback`, `pregen`, `trim`, `backup`, `restart`, `config`, ...) |

They are not in the command tree players get, so they are not suggested either. Every other
Vanilla command works; `/soulshale session mark [<note>]` marks a strange moment in the
recorded session. A refused console line is answered with the reason, for example:

```json
{"id":3,"ok":false,"error":"not allowed: /stop: use the Stop button of the panel"}
```

Only the control socket's source `admin` (the hosting's operator) runs the refused commands.

## The control socket

A Unix stream socket the server creates (mode 0660, a stale socket file is replaced), for
several clients at once. Every line is one JSON object; a request's `id` comes back in its
answer. Answers have `"ok": true` or `"ok": false` with an `error`.

| Request | Answer |
|---|---|
| `{"op":"state"}` | `state` (`starting`, `awake`, `asleep`, `stopping`), `players`; awake also `max_players`, `version`, `mc_version`, `tick_p95_ms` |
| `{"op":"run","line":"gamerule keep_inventory true","source":"console"}` | `feedback`: the command's messages, one per entry. `source` is `ui`, `console` or `admin`; the line has no slash, control characters are removed, at most 1000 characters |
| `{"op":"query","what":"ops"}` | `data`: `ops` `[{"name","level"}]`, `whitelist` `{"enabled","names"}`, `bans` (names), `difficulty` (`"normal"`), `gamerules` (`{"keep_inventory":false,...}`) |
| `{"op":"save"}` | once everything is saved and written |
| `{"op":"backup","name":"last-sleep"}` | `path`: the zip archive (`backups/<level-name>-<time>-<name>.zip`, entries `world/...`) once written. The name is optional (letters, digits, `-`, `_`); named backups are not rotated |
| `{"op":"export","path":"/abs/world.zip"}` | `path`: the whole world (`world/level.dat`, `world/region/`, `world/DIM-1/`, `world/playerdata/`, ...) as one zip archive, after a save, while players stay online |
| `{"op":"move_out"}` | `transferred`: every player was sent to the address they joined with (Vanilla's transfer), then the server stops |
| `{"op":"stop"}` | the server stops like `/stop` |
| `{"op":"log_tail","lines":500}` | `lines`: the last console lines (at most 1000) |

Events go to every client without being asked for:

```json
{"event":"log","line":"[10:21:07] [Server thread/INFO]: Alex joined the game"}
{"event":"players","count":3}
{"event":"sleep"}
{"event":"wake"}
{"event":"stopping"}
```

Requests that need the server wait while it starts. When the server falls asleep
(`performance.sleep`), the clients get `sleep` and are disconnected; the sleeping process
keeps the socket and answers `state` (`asleep`), `stop`, `move_out` (a stop) and `log_tail`
(from `logs/latest.log`) itself. Any other request wakes the server, which then answers it on
the same connection and sends it `wake`.

## Recordings

A session folder that is finished gets an empty file `complete` (after its snapshot is
converted and its last checkpoint written): the agent uploads or moves only folders with it.
