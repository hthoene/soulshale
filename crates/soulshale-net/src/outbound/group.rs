//! Packets that belong together in a connection's queue ([`SharedGroup`]).

use super::{Out, OutReceiver, Outbound, Wire, encode_frame};
use crate::compression;
use soulshale_protocol::SharedGroup;
use std::sync::Arc;

impl Outbound {
    /// Queues shared packets that belong together as one message. Large ones go one by one, as
    /// their frames depend on the connection.
    pub fn send_group(&self, group: &Arc<SharedGroup>) -> bool {
        let packets = group.packets();
        if packets.iter().any(|p| p.len() >= compression::MIN_BYTES) {
            return packets.iter().all(|p| self.send_shared(p));
        }
        self.push(Out::Group(Arc::clone(group)), group.bytes())
    }
}

impl OutReceiver {
    /// `msg`, or with `single` the first packet of a group; its others come next. The listeners
    /// of the packet tap and a virtual client see single packets.
    pub(super) fn apart(&mut self, msg: Out, single: bool) -> Out {
        let Out::Group(group) = &msg else { return msg };
        if !single {
            return msg;
        }
        let packets = group.packets().iter();
        self.split
            .extend(packets.map(|p| Out::Shared(Arc::clone(p))));
        self.split.pop_front().unwrap_or(msg)
    }
}

impl Wire {
    /// Appends the packets of a group: their joined frames, or one by one for a client of an older
    /// version and where they cannot be joined. Returns false when the connection is to close.
    pub(super) fn write_group(&mut self, group: &SharedGroup) -> bool {
        if self.adapter.is_none() {
            let threshold = self.encoder.threshold();
            let codec = &mut self.codec;
            let joined = group.joined(threshold, |body, out| {
                encode_frame(body, threshold, codec, out).is_ok()
            });
            if let Some(frames) = joined {
                self.encoder.frame(frames, &mut self.buf);
                return true;
            }
        }
        let mut packets = group.packets().iter();
        packets.all(|p| self.write(Out::Shared(Arc::clone(p))))
    }
}
