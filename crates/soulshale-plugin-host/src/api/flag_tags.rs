//! Flags of entities that `entities.get` and `get_many` answered as numbers before
//! `soulshale.entities` [`SINCE`]: a plugin built before it still gets [`value_tag::FLOAT`].

use std::sync::atomic::Ordering;

use soulshale_abi::entities::prop;
use soulshale_abi::{Ctx, Value, value_tag};

/// The first minor version of `soulshale.entities` whose plugins get these flags as flags.
pub(crate) const SINCE: u16 = 36;

/// Those flags.
fn was_number(p: u32) -> bool {
    matches!(
        p,
        prop::GLIDING
            | prop::SWIMMING
            | prop::TAMED
            | prop::PLAYING_DEAD
            | prop::SHIVERING
            | prop::CHARGING
    )
}

/// Tags the `values` of `props` as the plugin of `raw` knows them.
pub(crate) fn as_asked(raw: Ctx, props: &[u32], values: &mut [Value]) {
    if !props.iter().any(|&p| was_number(p)) || knows(raw) {
        return;
    }
    for (_, value) in (props.iter().zip(values)).filter(|(p, _)| was_number(**p)) {
        if value.tag == value_tag::BOOL {
            value.tag = value_tag::FLOAT;
            value.f = f64::from(u8::from(value.i != 0));
            value.i = 0;
        }
    }
}

/// Whether the plugin of `raw` asked for a version that has them as flags.
fn knows(raw: Ctx) -> bool {
    let mut minor = 0;
    let known = super::with_context(raw, |ctx| {
        minor = ctx.plugin.entities_minor.load(Ordering::Acquire);
        Ok(())
    });
    known.is_ok() && minor >= SINCE
}
