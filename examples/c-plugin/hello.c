/*
 * A plugin in C: greets players when they join, through the C header of the plugin ABI.
 *
 * Build it as a shared library next to its plugin.toml, with the target triple of the server
 * (the one `soulshale --version` prints):
 *
 *   cc -shared -fPIC -O2 -I <soulshale>/crates/soulshale-abi/include \
 *      -DSS_TARGET='"x86_64-unknown-linux-gnu"' -o libhello_c.so hello.c
 */

#include <string.h>

#include "soulshale.h"

#ifndef SS_TARGET
#error "define SS_TARGET as the server's target triple"
#endif

static const SsHostRoot *root;
static SsPluginId self;
static const SsPlayers *players;
static const SsEvents *events;

static SsStr str(const char *s) {
    SsStr out = { (const uint8_t *)s, strlen(s) };
    return out;
}

static SsStatus on_join(void *user, SsContext *ctx, SsEventHeader *header) {
    (void)user;
    (void)ctx;
    const SsPlayerJoinEvent *join = (const SsPlayerJoinEvent *)header;
    SsText text = { str("Hello from C!"), SS_TEXT_FORMAT_PLAIN };
    return players->send_message(self, join->player, text);
}

static SsStatus load(const SsHostRoot *host, SsPluginId plugin) {
    root = host;
    self = plugin;
    uint16_t minor = 0;
    players = root->interface(plugin, str(SS_PLAYERS_NAME), SS_PLAYERS_MAJOR, SS_PLAYERS_MINOR, &minor);
    events = root->interface(plugin, str(SS_EVENTS_NAME), SS_EVENTS_MAJOR, SS_EVENTS_MINOR, &minor);
    if (players == NULL || events == NULL) {
        return SS_STATUS_UNSUPPORTED;
    }
    SsSubscribeSpec spec = {
        sizeof(SsSubscribeSpec), SS_EVENT_PLAYER_JOIN, 0, 0, on_join, NULL, NULL,
    };
    uint64_t handler = 0;
    return events->subscribe(plugin, &spec, &handler);
}

static SsStatus lifecycle(SsContext *ctx) {
    (void)ctx;
    return SS_STATUS_OK;
}

const SsPluginInfo *soulshale_plugin_abi(void) {
    static SsPluginInfo info;
    info.size = sizeof(SsPluginInfo);
    info.abi_major = 1;
    info.abi_minor = 0;
    info.panic_strategy = SS_PANIC_STRATEGY_UNWIND;
    info.data_version = 0;
    info.sdk_version = str("c");
    info.target = str(SS_TARGET);
    info.flags = 0;
    info.load = load;
    info.enable = lifecycle;
    info.disable = lifecycle;
    info.save_state = NULL;
    info.restore_state = NULL;
    return &info;
}
