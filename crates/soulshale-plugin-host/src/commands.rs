//! Plugin commands: trees copied at registration, added to the server's Brigadier tree before
//! the server starts, and run through the plugin's callbacks.
//!
//! A command node of a plugin carries a key from [`PluginHost::register_commands`]'s mapping of
//! `(tree << 16) | command number`; suggestion providers are named
//! `soulshale-plugin:<tree>:<provider>`. A development reload keeps the trees and replaces the
//! callbacks.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError, RwLock};

use soulshale_abi::commands::{self as cmd, arg, node, sender};
use soulshale_abi::{self as abi, status};
use soulshale_command::{ArgumentType, Builder, Dispatcher, StringKind, argument, literal};

use crate::api::Error;
use crate::context::{CallCtx, str_checked};
use crate::{Inner, Plugin, PluginHost, SendPtr};

/// Prefix of the suggestion provider names of plugin arguments.
pub const SUGGEST_PREFIX: &str = "soulshale-plugin:";

/// Who runs a plugin command.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sender {
    /// One of [`sender`]; with `CONSOLE` (the default) a sender with a player counts
    /// as `PLAYER`.
    pub kind: u32,
    /// The player (or entity for `ENTITY`), `None` for the console and command blocks.
    pub player: Option<u128>,
    /// The sender's world.
    pub world: Option<u32>,
    /// The sender's position.
    pub pos: [f64; 3],
}

/// A parsed argument value.
#[derive(Clone, Debug, PartialEq)]
pub enum ArgValue {
    /// `bool`.
    Bool(bool),
    /// `integer`.
    Integer(i64),
    /// `long`.
    Long(i64),
    /// `float`.
    Float(f64),
    /// `double`.
    Double(f64),
    /// Any string argument.
    Text(String),
    /// Selected players.
    Players(Vec<u128>),
    /// A resolved block position.
    Pos([i32; 3]),
    /// Selected entities.
    Entities(Vec<u128>),
    /// A resolved position.
    Vec3([f64; 3]),
    /// A resolved rotation: yaw and pitch.
    Rotation([f64; 2]),
    /// A value of an argument type plugins get as text ([`arg`] kind and the text).
    Raw(u32, String),
    /// A value of an argument type plugins get as an integer ([`arg`] kind and value).
    Int(u32, i64),
}

/// A parsed argument.
#[derive(Clone, Debug, PartialEq)]
pub struct Arg {
    /// The argument's name.
    pub name: String,
    /// Its value.
    pub value: ArgValue,
}

#[derive(Clone, Debug, PartialEq)]
struct Node {
    parent: Option<usize>,
    literal: bool,
    name: String,
    arg_type: u32,
    min: Option<f64>,
    max: Option<f64>,
    level: u8,
    permission: Option<String>,
    executes: u32,
    suggests: u32,
}

/// The callbacks of a tree.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Callbacks {
    execute: cmd::CommandFn,
    suggest: Option<cmd::SuggestFn>,
}

#[derive(Debug)]
struct Tree {
    plugin: u32,
    nodes: Vec<Node>,
    callbacks: Callbacks,
    user: SendPtr,
}

#[derive(Debug, Default)]
pub(crate) struct Commands {
    trees: RwLock<Vec<Tree>>,
    /// How many trees the server's dispatcher has; trees after it were added after the start
    /// and wait for [`PluginHost::add_late_commands`].
    applied: AtomicUsize,
    /// Set by a registration after the start; one atomic load per tick otherwise.
    late: AtomicBool,
    /// During a development reload: the plugin and how many of its trees were registered again.
    reload: Mutex<Option<(u32, usize)>>,
    /// Set when a child plugin's trees were dropped: the server builds its tree anew.
    rebuild: AtomicBool,
}

/// The nodes of a spec.
fn copy_nodes(nodes: &[cmd::CommandNode]) -> Result<Vec<Node>, String> {
    if nodes.is_empty() || nodes.len() > MAX_NODES {
        return Err("a command needs 1 to 4096 nodes".into());
    }
    nodes
        .iter()
        .enumerate()
        .map(|(i, n)| copy_node(i, n))
        .collect()
}

/// The most nodes of a tree.
const MAX_NODES: usize = 4096;

/// Checks and copies node `i` of a tree.
fn copy_node(i: usize, raw: &cmd::CommandNode) -> Result<Node, String> {
    // SAFETY: the plugin's strings are valid for the call.
    let name = unsafe { str_checked(raw.name) }.ok_or("a node name is not UTF-8")?;
    // SAFETY: as above.
    let permission = unsafe { str_checked(raw.permission) }.ok_or("a permission is not UTF-8")?;
    if name.is_empty() || name.len() > 64 || name.contains(' ') {
        return Err(format!("invalid node name {name:?}"));
    }
    let parent = (raw.parent != cmd::node_index::ROOT)
        .then(|| usize::try_from(raw.parent).unwrap_or(usize::MAX));
    if parent.is_some_and(|p| p >= i) || (i > 0 && parent.is_none()) {
        return Err("node parents must come first, with one root".into());
    }
    if raw.kind == node::ARGUMENT && raw.arg_type > arg::UUID {
        return Err(format!("unknown argument type {}", raw.arg_type));
    }
    if raw.executes > 0xffff || raw.suggests > 0xffff {
        return Err("command and provider numbers must be below 65536".into());
    }
    Ok(Node {
        parent,
        literal: raw.kind != node::ARGUMENT,
        name: name.to_owned(),
        arg_type: raw.arg_type,
        min: (raw.has_min != 0).then_some(raw.min),
        max: (raw.has_max != 0).then_some(raw.max),
        level: u8::try_from(raw.level.min(4)).unwrap_or(4),
        permission: (!permission.is_empty()).then(|| permission.to_owned()),
        executes: raw.executes,
        suggests: raw.suggests,
    })
}

impl Commands {
    /// Adds the tree of a spec.
    pub(crate) fn register(
        &self,
        inner: &Inner,
        plugin: &Plugin,
        spec: &cmd::CommandSpec,
    ) -> crate::api::Result<()> {
        if (spec.size as usize) < size_of::<cmd::CommandSpec>() {
            return Err(Error::invalid("the command spec is too small"));
        }
        // SAFETY: the plugin passes nodes valid for the call.
        let nodes = unsafe { crate::api::generate::items_arg(spec.nodes) };
        let nodes = copy_nodes(nodes).map_err(|e| {
            log::error!("[{}] Invalid command: {e}", plugin.id());
            Error::invalid(e)
        })?;
        let callbacks = Callbacks {
            execute: spec.execute,
            suggest: spec.suggest,
        };
        self.add(inner, plugin, nodes, callbacks, spec.user)
    }

    /// Adds a checked tree; during a development reload it replaces the callbacks of the
    /// plugin's tree of the same place.
    fn add(
        &self,
        inner: &Inner,
        plugin: &Plugin,
        nodes: Vec<Node>,
        callbacks: Callbacks,
        user: *mut std::ffi::c_void,
    ) -> crate::api::Result<()> {
        let late = !inner.may_register(plugin);
        // A disabled (or unloaded) plugin registers nothing after the start.
        if late && !plugin.enabled.load(Ordering::Acquire) {
            return Err(Error::wrong_phase());
        }
        let mut trees = self.trees.write().unwrap_or_else(PoisonError::into_inner);
        if inner.is_reloading(plugin) {
            let mut reload = self.reload.lock().unwrap_or_else(PoisonError::into_inner);
            let Some((_, done)) = reload.as_mut() else {
                return Err(Error::wrong_phase());
            };
            let existing = trees
                .iter_mut()
                .filter(|t| t.plugin == plugin.local)
                .nth(*done);
            *done += 1;
            let name = nodes.first().map_or("", |n| n.name.as_str());
            match existing {
                Some(tree) => {
                    if tree.nodes != nodes {
                        log::warn!(
                            "[{}] The command /{name} changed; its new syntax takes effect after a restart",
                            plugin.id(),
                        );
                    }
                    tree.callbacks = callbacks;
                    tree.user = SendPtr(user);
                }
                None => log::warn!(
                    "[{}] The new command /{name} takes effect after a restart",
                    plugin.id(),
                ),
            }
            return Ok(());
        }
        if trees.len() >= 0xffff {
            return Err(Error::new(status::ERROR, "too many command trees"));
        }
        trees.push(Tree {
            plugin: plugin.local,
            nodes,
            callbacks,
            user: SendPtr(user),
        });
        if late {
            self.late.store(true, Ordering::Release);
        }
        Ok(())
    }

    /// Starts counting the re-registered trees of a reloaded plugin.
    pub(crate) fn begin_reload(&self, plugin: u32) {
        *self.reload.lock().unwrap_or_else(PoisonError::into_inner) = Some((plugin, 0));
    }

    /// Empties the trees of a restarted plugin: the next dispatcher the server builds leaves
    /// them out (their places stay, so the keys of the other trees do not change).
    /// Asks the server to build its command tree anew ([`PluginHost::take_commands_rebuild`]).
    pub(crate) fn request_rebuild(&self) {
        self.rebuild.store(true, Ordering::Release);
    }

    pub(crate) fn drop_plugin(&self, plugin: u32) {
        let mut trees = self.trees.write().unwrap_or_else(PoisonError::into_inner);
        for tree in trees.iter_mut().filter(|t| t.plugin == plugin) {
            tree.nodes.clear();
        }
    }
}

fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

fn argument_type(node: &Node) -> ArgumentType {
    let int = |v: Option<f64>| v.map(|v| v.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32);
    match node.arg_type {
        arg::BOOL => ArgumentType::Bool,
        arg::INTEGER => ArgumentType::Integer {
            min: int(node.min),
            max: int(node.max),
        },
        arg::LONG => ArgumentType::Long {
            min: node.min.map(|v| v as i64),
            max: node.max.map(|v| v as i64),
        },
        arg::FLOAT => ArgumentType::Float {
            min: node.min.map(|v| v as f32),
            max: node.max.map(|v| v as f32),
        },
        arg::DOUBLE => ArgumentType::Double {
            min: node.min,
            max: node.max,
        },
        arg::WORD => ArgumentType::String(StringKind::SingleWord),
        arg::STRING => ArgumentType::String(StringKind::QuotablePhrase),
        arg::GREEDY_STRING => ArgumentType::String(StringKind::GreedyPhrase),
        arg::PLAYER => ArgumentType::Entity {
            single: true,
            players_only: true,
        },
        arg::PLAYERS => ArgumentType::Entity {
            single: false,
            players_only: true,
        },
        arg::ENTITY => ArgumentType::Entity {
            single: true,
            players_only: false,
        },
        arg::ENTITIES => ArgumentType::Entity {
            single: false,
            players_only: false,
        },
        arg::VEC3 => ArgumentType::Vec3 { center: true },
        arg::ROTATION => ArgumentType::Rotation,
        arg::IDENTIFIER => ArgumentType::Identifier,
        arg::BLOCK_STATE => ArgumentType::BlockState,
        arg::ITEM_STACK => ArgumentType::ItemStack,
        arg::COMPONENT => ArgumentType::Component,
        arg::NBT_COMPOUND => ArgumentType::NbtCompound,
        arg::GAME_MODE => ArgumentType::GameMode,
        arg::TIME => ArgumentType::Time { min: 0 },
        arg::UUID => ArgumentType::Uuid,
        _ => ArgumentType::BlockPos,
    }
}

impl PluginHost {
    /// Adds the plugins' command trees to `dispatcher`; `key` maps a plugin command number to
    /// the dispatcher's command key. A plugin's top-level name replaces a Vanilla command of
    /// that name (renamed to `minecraft:<name>`), not an earlier plugin's.
    pub fn register_commands<C: Copy>(
        &self,
        dispatcher: &mut Dispatcher<C>,
        key: impl Fn(u32) -> C,
    ) {
        let commands = &self.inner.commands;
        let trees = commands
            .trees
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        self.add_trees(dispatcher, &trees, 0, &key);
        commands.applied.store(trees.len(), Ordering::Release);
    }

    /// Whether a removed child plugin's commands must leave the server's command tree: the
    /// server builds it anew ([`Self::register_commands`]); true once per removal.
    pub fn take_commands_rebuild(&self) -> bool {
        self.inner.commands.rebuild.swap(false, Ordering::AcqRel)
    }

    /// Whether plugins registered commands since the last [`Self::add_late_commands`].
    pub fn late_commands_pending(&self) -> bool {
        self.inner.commands.late.load(Ordering::Acquire)
    }

    /// The commands plugins registered after the start, collected since the last
    /// call: a copy of `dispatcher` with their trees appended (existing nodes keep their ids),
    /// or `None` when there are none. Callers serialize the calls (the server under the lock
    /// of its command tree).
    pub fn add_late_commands<C: Copy>(
        &self,
        dispatcher: &Dispatcher<C>,
        key: impl Fn(u32) -> C,
    ) -> Option<Dispatcher<C>> {
        let commands = &self.inner.commands;
        if !commands.late.swap(false, Ordering::AcqRel) {
            return None;
        }
        let trees = commands
            .trees
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        let from = commands.applied.load(Ordering::Acquire);
        if from >= trees.len() {
            return None;
        }
        let mut copy = dispatcher.clone();
        self.add_trees(&mut copy, &trees, from, &key);
        commands.applied.store(trees.len(), Ordering::Release);
        Some(copy)
    }

    fn add_trees<C: Copy>(
        &self,
        dispatcher: &mut Dispatcher<C>,
        trees: &[Tree],
        from: usize,
        key: &impl Fn(u32) -> C,
    ) {
        for (index, tree) in trees.iter().enumerate().skip(from) {
            let Some(root) = tree.nodes.first() else {
                continue;
            };
            // Late trees of a plugin disabled before they were applied are dropped.
            if from > 0
                && self
                    .inner
                    .plugin(tree.plugin)
                    .is_some_and(|p| !p.enabled.load(Ordering::Acquire))
            {
                continue;
            }
            let id = self
                .inner
                .plugin(tree.plugin)
                .map(|p| p.id().to_owned())
                .unwrap_or_default();
            if !root.literal {
                log::error!(
                    "[{id}] A command must start with a literal; /{} is skipped",
                    root.name
                );
                continue;
            }
            if dispatcher
                .child(Dispatcher::<C>::ROOT, &root.name)
                .is_some()
            {
                // Like Paper's command map: a plugin's command takes the label of a Vanilla
                // one, which stays reachable as `minecraft:<label>`; an earlier plugin's
                // command is kept.
                let plugins_own = trees
                    .iter()
                    .take(index)
                    .any(|t| t.nodes.first().is_some_and(|r| r.name == root.name));
                let namespaced = format!("minecraft:{}", root.name);
                if plugins_own || !dispatcher.rename_command(&root.name, &namespaced) {
                    log::debug!(
                        "[{id}] The command /{} already exists; the plugin's one is skipped",
                        root.name
                    );
                    continue;
                }
            }
            let tree_index = u32::try_from(index).unwrap_or(0);
            dispatcher.register(build(tree, 0, tree_index, key));
        }
    }

    /// Runs plugin command `command` (the number given to the key mapping). `world` is the
    /// sender's world when the caller owns it. Returns the command's result, `None` when the
    /// plugin failed or is disabled. It may nest into a call of the plugin on this thread (the
    /// plugin ran the line itself).
    pub fn execute_command(
        &self,
        command: u32,
        sender: &Sender,
        line: &str,
        args: &[Arg],
        world: Option<&mut dyn crate::api::World>,
    ) -> Option<i32> {
        let (tree_index, number) = (command >> 16, command & 0xffff);
        // Copied out: no lock is held while the plugin runs (it may register commands, and
        // another thread may wait for it).
        let (plugin, callbacks, user) = {
            let trees = self
                .inner
                .commands
                .trees
                .read()
                .unwrap_or_else(PoisonError::into_inner);
            let tree = trees.get(usize::try_from(tree_index).ok()?)?;
            (self.inner.plugin(tree.plugin)?, tree.callbacks, tree.user)
        };
        let mut result = 0;
        let mut ctx = CallCtx::new(world, &plugin);
        let (raw_args, _entities) = encode_args(args);
        let invocation = cmd::CommandInvocation {
            size: soulshale_abi::size_of::<cmd::CommandInvocation>(),
            command: number,
            sender: encode_sender(&self.inner, sender),
            line: abi::Str::new(line),
            args: abi::Items::new(&raw_args),
        };
        let execute = callbacks.execute;
        let s = plugin.call_command(|| {
            // SAFETY: the plugin's callback and user data live as long as its library; the
            // records, strings and context are valid for the call.
            unsafe { execute(user.0, ctx.as_raw(), &raw const invocation, &raw mut result) }
        });
        (s == status::OK).then_some(result)
    }

    /// Answers a plugin's suggestion provider (`provider` as registered in the tree).
    pub fn suggest(
        &self,
        provider: &str,
        sender: &Sender,
        args: &[Arg],
        remaining: &str,
    ) -> Vec<String> {
        let Some((tree_index, number)) = provider
            .strip_prefix(SUGGEST_PREFIX)
            .and_then(|rest| rest.split_once(':'))
            .and_then(|(t, n)| Some((t.parse::<usize>().ok()?, n.parse::<u32>().ok()?)))
        else {
            return Vec::new();
        };
        // Copied out as in `execute_command`.
        let found = {
            let trees = self
                .inner
                .commands
                .trees
                .read()
                .unwrap_or_else(PoisonError::into_inner);
            trees
                .get(tree_index)
                .and_then(|tree| Some((tree.callbacks, self.inner.plugin(tree.plugin)?, tree.user)))
        };
        let Some((callbacks, plugin, user)) = found else {
            return Vec::new();
        };
        let mut out: Vec<String> = Vec::new();
        let mut ctx = CallCtx::new(None, &plugin);
        if let Some(suggest) = callbacks.suggest {
            let (raw_args, _entities) = encode_args(args);
            let request = cmd::SuggestRequest {
                size: soulshale_abi::size_of::<cmd::SuggestRequest>(),
                provider: number,
                sender: encode_sender(&self.inner, sender),
                remaining: abi::Str::new(remaining),
                args: abi::Items::new(&raw_args),
            };
            let sink = abi::ListSink::<abi::Str> {
                size: soulshale_abi::size_of::<abi::ListSink<abi::Str>>(),
                state: std::ptr::from_mut(&mut out).cast(),
                push: push_suggestion,
            };
            plugin.call("a suggestion provider", || {
                // SAFETY: as in `execute_command`.
                unsafe { suggest(user.0, ctx.as_raw(), &raw const request, &raw const sink) }
            });
        }
        out
    }
}

/// Largest number of suggestions taken from one provider call.
const MAX_SUGGESTIONS: usize = 10_000;

unsafe extern "C" fn push_suggestion(state: *mut std::ffi::c_void, text: *const abi::Str) {
    let _ = std::panic::catch_unwind(|| {
        // SAFETY: the host passes its own `Vec<String>` as state for the call.
        let Some(out) = (unsafe { state.cast::<Vec<String>>().as_mut() }) else {
            return;
        };
        // SAFETY: the plugin passes a string record valid for the call, or null; its string
        // is valid for the call.
        if let Some(s) = unsafe { text.as_ref() }.and_then(|t| unsafe { str_checked(*t) })
            && out.len() < MAX_SUGGESTIONS
            && s.len() <= 256
        {
            out.push(s.to_owned());
        }
    });
}

fn build<C: Copy>(
    tree: &Tree,
    index: usize,
    tree_index: u32,
    key: &impl Fn(u32) -> C,
) -> Builder<C> {
    let Some(node) = tree.nodes.get(index) else {
        return literal("");
    };
    let mut b = if node.literal {
        literal(&node.name)
    } else {
        argument(&node.name, argument_type(node))
    };
    b = b.requires(node.level);
    if let Some(permission) = &node.permission {
        b = b.permission(leak(permission.clone()));
    }
    if node.executes != 0 {
        b = b.executes(key((tree_index << 16) | node.executes));
    }
    if node.suggests != 0 && !node.literal {
        b = b.suggests(leak(format!(
            "{SUGGEST_PREFIX}{tree_index}:{}",
            node.suggests
        )));
    }
    for (child, _) in tree
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.parent == Some(index))
    {
        b = b.then(build(tree, child, tree_index, key));
    }
    b
}

pub(crate) fn encode_sender(inner: &Inner, sender: &Sender) -> cmd::Sender {
    cmd::Sender {
        kind: if sender.kind != sender::CONSOLE {
            sender.kind
        } else if sender.player.is_some() {
            sender::PLAYER
        } else {
            sender::CONSOLE
        },
        entity: abi::Uuid::from_u128(sender.player.unwrap_or(0)),
        world: match (sender.world, inner.server()) {
            (Some(index), Some(server)) => crate::api::world_handle(server.api(), index),
            _ => abi::WorldHandle::NONE,
        },
        pos: abi::Vec3 {
            x: sender.pos[0],
            y: sender.pos[1],
            z: sender.pos[2],
        },
    }
}

/// The records of `args` and the entity arrays they point to (keep both alive).
fn encode_args(args: &[Arg]) -> (Vec<cmd::CommandArg>, Vec<Vec<abi::Uuid>>) {
    let entities: Vec<Vec<abi::Uuid>> = args
        .iter()
        .map(|a| match &a.value {
            ArgValue::Players(p) | ArgValue::Entities(p) => {
                p.iter().map(|u| abi::Uuid::from_u128(*u)).collect()
            }
            _ => Vec::new(),
        })
        .collect();
    let records = args
        .iter()
        .zip(&entities)
        .map(|(a, entities)| {
            let mut r = cmd::CommandArg {
                name: abi::Str::new(&a.name),
                kind: arg::BOOL,
                integer: 0,
                number: 0.0,
                text: abi::Str::EMPTY,
                pos: abi::BlockPos { x: 0, y: 0, z: 0 },
                vec: abi::Vec3 {
                    x: 0.0,
                    y: 0.0,
                    z: 0.0,
                },
                entities: abi::Items::new(entities),
            };
            match &a.value {
                ArgValue::Bool(b) => r.integer = i64::from(*b),
                ArgValue::Integer(v) => (r.kind, r.integer) = (arg::INTEGER, *v),
                ArgValue::Long(v) => (r.kind, r.integer) = (arg::LONG, *v),
                ArgValue::Float(v) => (r.kind, r.number) = (arg::FLOAT, *v),
                ArgValue::Double(v) => (r.kind, r.number) = (arg::DOUBLE, *v),
                ArgValue::Text(s) => (r.kind, r.text) = (arg::STRING, abi::Str::new(s)),
                ArgValue::Players(_) => r.kind = arg::PLAYERS,
                ArgValue::Entities(_) => r.kind = arg::ENTITIES,
                ArgValue::Vec3([x, y, z]) => {
                    (r.kind, r.vec) = (
                        arg::VEC3,
                        abi::Vec3 {
                            x: *x,
                            y: *y,
                            z: *z,
                        },
                    );
                }
                ArgValue::Rotation([yaw, pitch]) => {
                    (r.kind, r.vec) = (
                        arg::ROTATION,
                        abi::Vec3 {
                            x: *yaw,
                            y: *pitch,
                            z: 0.0,
                        },
                    );
                }
                ArgValue::Raw(kind, s) => (r.kind, r.text) = (*kind, abi::Str::new(s)),
                ArgValue::Int(kind, v) => (r.kind, r.integer) = (*kind, *v),
                ArgValue::Pos([x, y, z]) => {
                    (r.kind, r.pos) = (
                        arg::BLOCK_POS,
                        abi::BlockPos {
                            x: *x,
                            y: *y,
                            z: *z,
                        },
                    );
                }
            }
            r
        })
        .collect();
    (records, entities)
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" fn execute(
        _: *mut std::ffi::c_void,
        _: abi::Ctx,
        _: *const cmd::CommandInvocation,
        _: *mut i32,
    ) -> abi::Status {
        status::OK
    }

    struct Op;

    impl soulshale_command::Source for Op {
        fn permission_level(&self) -> u8 {
            4
        }

        fn online_player_names(&self) -> Vec<String> {
            Vec::new()
        }
    }

    fn node(parent: Option<usize>, literal: bool, name: &str) -> Node {
        Node {
            parent,
            literal,
            name: name.into(),
            arg_type: arg::WORD,
            min: None,
            max: None,
            level: 0,
            permission: None,
            executes: 1,
            suggests: 0,
        }
    }

    fn push(host: &PluginHost, name: &str, late: bool) {
        let commands = &host.inner.commands;
        commands
            .trees
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Tree {
                plugin: 0,
                nodes: vec![node(None, true, name), node(Some(0), false, "word")],
                callbacks: Callbacks {
                    execute,
                    suggest: None,
                },
                user: SendPtr(std::ptr::null_mut()),
            });
        if late {
            commands.late.store(true, Ordering::Release);
        }
    }

    #[test]
    fn late_commands_are_appended_once_per_call() {
        let host = PluginHost::empty();
        push(&host, "early", false);
        let mut dispatcher = Dispatcher::<u32>::new();
        host.register_commands(&mut dispatcher, |n| n);
        let early = dispatcher.find(&["early"]);
        assert!(early.is_some());
        assert!(host.add_late_commands(&dispatcher, |n| n).is_none());

        push(&host, "/set", true);
        push(&host, "worldedit:/set", true);
        push(&host, "early", true);
        let next = host
            .add_late_commands(&dispatcher, |n| n)
            .expect("late trees are added");
        assert_eq!(
            next.find(&["early"]),
            early,
            "existing nodes keep their ids"
        );
        let set = next.find(&["/set"]).expect("/set is added");
        assert_eq!(next.node(set).and_then(|n| n.command), Some(1 << 16 | 1));
        assert!(next.find(&["worldedit:/set"]).is_some());
        assert!(
            dispatcher.find(&["/set"]).is_none(),
            "the old tree is unchanged"
        );
        assert!(host.add_late_commands(&next, |n| n).is_none());
    }

    #[test]
    fn a_parsed_command_runs_the_same_after_late_commands() {
        let host = PluginHost::empty();
        push(&host, "early", false);
        let mut dispatcher = Dispatcher::<u32>::new();
        host.register_commands(&mut dispatcher, |n| n);
        // A compiled function keeps the parse of the old tree (node ids into it).
        let compiled = dispatcher.parse_command("early abc", &Op).expect("parses");
        push(&host, "late", true);
        let next = host
            .add_late_commands(&dispatcher, |n| n)
            .expect("late trees are added");
        for arg in compiled.args.iter() {
            assert_eq!(
                format!("{:?}", next.node(arg.node).map(|n| &n.kind)),
                format!("{:?}", dispatcher.node(arg.node).map(|n| &n.kind)),
            );
        }
        let again = next.parse_command("early abc", &Op).expect("parses");
        assert_eq!(again.command, compiled.command);
        assert_eq!(format!("{:?}", again.args), format!("{:?}", compiled.args));
        assert!(next.parse_command("late x", &Op).is_ok());
    }

    #[test]
    fn invalid_trees_change_nothing() {
        let host = PluginHost::empty();
        let mut dispatcher = Dispatcher::<u32>::new();
        host.register_commands(&mut dispatcher, |n| n);
        assert!(copy_nodes(&[]).is_err());
        let commands = &host.inner.commands;
        assert!(!commands.late.load(Ordering::Acquire));
        assert!(host.add_late_commands(&dispatcher, |n| n).is_none());
        // Late trees whose name exists already leave the tree as it was.
        push(&host, "dup", false);
        let mut dispatcher = Dispatcher::<u32>::new();
        host.register_commands(&mut dispatcher, |n| n);
        push(&host, "dup", true);
        let next = host
            .add_late_commands(&dispatcher, |n| n)
            .expect("a copy is made");
        assert_eq!(
            format!("{:?}", next.find(&["dup", "word"])),
            format!("{:?}", dispatcher.find(&["dup", "word"]))
        );
        assert_eq!(
            next.parse_command("dup x", &Op).map(|p| p.command).ok(),
            Some(1)
        );
    }

    #[test]
    fn a_plugin_command_takes_the_label_of_a_vanilla_one() {
        let host = PluginHost::empty();
        push(&host, "tp", false);
        let mut dispatcher = Dispatcher::<u32>::new();
        dispatcher.register(
            literal("tp")
                .then(argument("word", ArgumentType::String(StringKind::SingleWord)).executes(99)),
        );
        host.register_commands(&mut dispatcher, |n| n);
        assert_eq!(
            dispatcher
                .parse_command("tp x", &Op)
                .map(|p| p.command)
                .ok(),
            Some(1)
        );
        assert_eq!(
            dispatcher
                .parse_command("minecraft:tp x", &Op)
                .map(|p| p.command)
                .ok(),
            Some(99)
        );
    }
}
