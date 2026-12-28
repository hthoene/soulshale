//! `soulshale.players` profiles of any player (`find_known`, `lookup_profile`,
//! `begin_lookup_profile`): online players,
//! the user cache and, in online mode, Mojang's services through the server's cached and
//! rate-limited [`ProfileLookup`](soulshale_net::profiles::ProfileLookup).

use std::sync::{Arc, Weak};

use soulshale_abi::players::{KnownPlayer, ProfileLookupSpec, profile_flag};
use soulshale_abi::{Str, Uuid as AbiUuid, status};
use soulshale_net::profiles::{Fetched, ProfileLookup};
use soulshale_plugin_host::ProfileLookupEnd;
use soulshale_plugin_host::api::{Caller, Error, Result};
use soulshale_protocol::types::{GameProfile, Property, Uuid};

use crate::player_list::Uuid as PlayerId;

use super::{PluginFrame, Services};

/// Now in milliseconds since the Unix epoch.
pub(super) fn now_millis() -> i64 {
    soulshale_platform::time::wall()
        .duration_since(soulshale_platform::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// `find_known`: an online player by name, else one the server's lists know.
pub(super) fn find_known(
    services: &Services,
    name: &str,
    out: &mut dyn FnMut(&KnownPlayer),
) -> Result<()> {
    let global = services.live()?;
    let roster = &global.parts().roster;
    let (uuid, name, last_seen) = if let Some(p) = roster.players.named(name) {
        (p.uuid.0, p.name, now_millis())
    } else {
        let (uuid, name) = roster
            .access
            .find_name(name)
            .ok_or_else(|| Error::not_found("no player of that name is known"))?;
        let seen = roster
            .access
            .known_users()
            .get(&uuid)
            .map_or(0, |(_, seen)| *seen);
        (uuid, name, seen)
    };
    out(&KnownPlayer {
        size: soulshale_abi::size_of::<KnownPlayer>(),
        player: AbiUuid::from_u128(uuid),
        name: Str::new(&name),
        last_seen,
    });
    Ok(())
}

/// A failed request to the services as a status.
fn failed<T>(fetched: &Fetched<T>) -> Error {
    match fetched {
        Fetched::Found(_) | Fetched::Missing => Error::not_found("no account has that profile"),
        Fetched::Limited => Error::new(status::LIMIT, "profile lookups are rate-limited"),
        Fetched::Unavailable => Error::new(status::ERROR, "the profile services do not answer"),
    }
}

/// What a plugin looks up, checked.
struct Query {
    name: String,
    id: Option<u128>,
    /// Also the skin.
    textures: bool,
    /// Only what the server knows already.
    cached: bool,
}

impl Query {
    fn new(name: &str, id: AbiUuid, flags: u32) -> Result<Self> {
        if flags & !(profile_flag::TEXTURES | profile_flag::CACHED) != 0 {
            return Err(Error::invalid("unknown profile flags"));
        }
        let id = Some(id.to_u128()).filter(|id| *id != 0);
        if name.is_empty() && id.is_none() {
            return Err(Error::invalid("a profile lookup needs a name or a UUID"));
        }
        if !name.is_empty() && !soulshale_net::is_valid_player_name(name) {
            return Err(Error::invalid("not a valid player name"));
        }
        Ok(Self {
            name: name.to_owned(),
            id,
            textures: flags & profile_flag::TEXTURES != 0,
            cached: flags & profile_flag::CACHED != 0,
        })
    }
}

/// A profile as far as the server knows it.
enum Known {
    /// Its JSON.
    Profile(String),
    /// The account service has to resolve the name first.
    AskName,
    /// The session server has to tell the profile of this UUID first.
    AskId(u128),
}

/// `lookup_profile`: Paper's `PlayerProfile.complete(textures)`.
pub(super) fn lookup_profile(
    services: &Services,
    may_wait: bool,
    name: &str,
    id: AbiUuid,
    flags: u32,
) -> Result<String> {
    let query = Query::new(name, id, flags)?;
    if !query.cached && !may_wait {
        return Err(Error::new(
            status::WRONG_OWNER,
            "a profile lookup waits for the services: call it from a background task or an own \
             thread, or use begin_lookup_profile",
        ));
    }
    let lookups = Arc::clone(&services.live()?.plugin().profiles);
    complete(&services.frame, &lookups.lookup, &query)
}

/// `begin_lookup_profile`: [`lookup_profile`] whose end the plugin hears later.
pub(super) fn begin_lookup_profile(
    services: &Services,
    caller: Caller<'_>,
    (name, id, flags): (&str, AbiUuid, u32),
    spec: &ProfileLookupSpec,
) -> Result<()> {
    let query = Query::new(name, id, flags)?;
    let global = services.live()?;
    let lookups = &global.plugin().profiles;
    caller.profile_lookup(spec, |reply| {
        let place = lookups.place(caller.number())?;
        let found = match known(&*global, &lookups.lookup, &query) {
            Ok(Known::Profile(profile)) => Ok(profile),
            Err(e) => Err(e),
            Ok(Known::AskName | Known::AskId(_)) => {
                let (frame, of_job) = (services.frame.clone(), Arc::clone(lookups));
                return lookups.run(Box::new(move || {
                    let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        complete(&frame, &of_job.lookup, &query)
                    }));
                    let found = found.unwrap_or_else(|_| {
                        Err(Error::new(
                            status::ERROR,
                            "the lookup panicked, see the log",
                        ))
                    });
                    reply(ProfileLookupEnd { found, place });
                }));
            }
        };
        reply(ProfileLookupEnd { found, place });
        Ok(())
    })
}

/// The profile of `query`; waits for the services where the server lacks something. Nothing holds
/// the server meanwhile, so that it can stop.
fn complete(
    frame: &Weak<dyn PluginFrame>,
    lookup: &ProfileLookup,
    query: &Query,
) -> Result<String> {
    // Each answer is in the cache for the next look.
    loop {
        let known = {
            let global = frame.upgrade().ok_or_else(Error::wrong_phase)?;
            known(&*global, lookup, query)?
        };
        match known {
            Known::Profile(profile) => return Ok(profile),
            Known::AskName => found(&lookup.by_name(&query.name, false))?,
            Known::AskId(id) => found(&lookup.by_id(id, false))?,
        }
    }
}

/// Whether a request to the services found something.
fn found<T>(fetched: &Fetched<T>) -> Result<()> {
    match fetched {
        Fetched::Found(_) => Ok(()),
        other => Err(failed(other)),
    }
}

/// The profile of `query` from the online players, the user cache and earlier answers, or which
/// request it needs.
fn known(global: &dyn PluginFrame, lookup: &ProfileLookup, query: &Query) -> Result<Known> {
    let roster = &global.parts().roster;
    let online_mode = roster.online_mode;
    let online = |id: u128| {
        roster.players.with(PlayerId(id), |p| {
            let props = &p.info.profile.properties;
            (
                p.info.profile.name.clone(),
                props
                    .iter()
                    .map(|q| Property {
                        name: q.name.clone(),
                        value: q.value.clone(),
                        signature: q.signature.clone(),
                    })
                    .collect::<Vec<_>>(),
            )
        })
    };
    // Name to UUID.
    let name = query.name.as_str();
    let (id, mut name) = match query.id {
        Some(id) => (id, (!name.is_empty()).then(|| name.to_owned())),
        None => {
            if let Some(p) = roster.players.named(name) {
                (p.uuid.0, Some(p.name))
            } else if let Some((id, spelled)) = roster.access.find_name(name) {
                (id, Some(spelled))
            } else if !online_mode {
                (Uuid::offline(name).0, Some(name.to_owned()))
            } else {
                match lookup.by_name(name, true) {
                    Fetched::Found((id, spelled)) => {
                        roster.access.remember_user(id, &spelled);
                        (id, Some(spelled))
                    }
                    Fetched::Unavailable if query.cached => {
                        return Err(Error::not_found("the server does not know that name"));
                    }
                    Fetched::Unavailable => return Ok(Known::AskName),
                    other => return Err(failed(&other)),
                }
            }
        }
    };
    let live = online(id);
    if name.is_none() {
        name = live
            .as_ref()
            .map(|(n, _)| n.clone())
            .or_else(|| roster.access.known_users().remove(&id).map(|(n, _)| n));
    }
    // UUID to name and properties.
    let mut properties = live.map(|(_, props)| props);
    if properties.is_none() && online_mode {
        // A request only for what the server lacks: the name, or the skin when asked for.
        let request = !query.cached && (name.is_none() || query.textures);
        match lookup.by_id(id, true) {
            Fetched::Found(profile) => {
                if name.is_none() {
                    roster.access.remember_user(id, &profile.name);
                    name = Some(profile.name);
                }
                properties = Some(profile.properties);
            }
            Fetched::Unavailable | Fetched::Missing if !request => {}
            Fetched::Unavailable => return Ok(Known::AskId(id)),
            other => return Err(failed(&other)),
        }
    }
    let name = name.ok_or_else(|| Error::not_found("the server does not know that UUID"))?;
    Ok(Known::Profile(profile_json(&GameProfile {
        id: Uuid(id),
        name,
        properties: properties.unwrap_or_default(),
    })))
}

/// The session server's profile JSON with the hyphenated UUID.
fn profile_json(profile: &GameProfile) -> String {
    let properties: Vec<serde_json::Value> = profile
        .properties
        .iter()
        .map(|p: &Property| match &p.signature {
            Some(sig) => serde_json::json!({"name": p.name, "value": p.value, "signature": sig}),
            None => serde_json::json!({"name": p.name, "value": p.value}),
        })
        .collect();
    serde_json::json!({
        "id": profile.id.text().as_str(),
        "name": profile.name,
        "properties": properties,
    })
    .to_string()
}
