//! The writer of a virtual connection (test bots, Bedrock players).

use super::{Out, OutReceiver, OutTap, charge, ordered, untranslatable};
use crate::sent_log::{SentLog, record};
use soulshale_multiversion::ClientboundHalf;
use soulshale_protocol::Encoded;
use soulshale_protocol::compress::Codec;
use soulshale_protocol::frame::for_each_body;
use soulshale_protocol::tap::{PacketTap, Peer};
use std::sync::Arc;

/// Forwards to a virtual connection: plain packet bodies, no framing, compression or cipher.
pub(crate) async fn virtual_writer(
    mut tx: crate::BodySender,
    mut rx: OutReceiver,
    sent: Arc<SentLog>,
    tap: Arc<PacketTap>,
    peer: Peer,
) {
    let queue = Arc::clone(rx.rx.queue());
    let mut adapter: Option<Box<ClientboundHalf>> = None;
    let mut tap = OutTap::new(tap, peer);
    let mut codec = Codec::default();
    'messages: while let Some(msg) = rx.recv().await {
        let msg = rx.apart(msg, true);
        queue.written(msg.queued());
        let (early, msg) = ordered(&mut tap, &rx.urgent, msg, &mut codec);
        let early = early.into_iter().map(|body| {
            queue.written(charge(body.len()));
            Out::Untapped(body)
        });
        for msg in early.chain(msg) {
            record(&sent, sent.now_ms(), &msg);
            let mut more = Vec::new();
            let body = match msg {
                Out::Batch(frames, threshold, _) | Out::Run(frames, threshold, _) => {
                    let mut bodies = Vec::new();
                    if for_each_body(&frames, threshold, |body| {
                        match adapter.as_mut() {
                            Some(a) => {
                                match a.translate(body) {
                                    Ok(Some(t)) => bodies.push(t.to_vec()),
                                    Ok(None) => {}
                                    Err(e) => untranslatable(a.version(), body, &e),
                                }
                                while let Some(t) = a.pending() {
                                    bodies.push(t.to_vec());
                                }
                            }
                            None => bodies.push(body.to_vec()),
                        }
                        Ok(true)
                    })
                    .is_err()
                    {
                        break 'messages;
                    }
                    for body in bodies {
                        if tx.send(body).await.is_err() {
                            return;
                        }
                    }
                    continue;
                }
                Out::Body(b) | Out::Untapped(b) => match adapter.as_mut() {
                    Some(a) => {
                        let version = a.version();
                        let t = a
                            .translate(&b)
                            .unwrap_or_else(|e| {
                                untranslatable(version, &b, &e);
                                None
                            })
                            .map(<[u8]>::to_vec);
                        while let Some(t) = a.pending() {
                            more.push(t.to_vec());
                        }
                        t
                    }
                    None => Some(b),
                },
                Out::Shared(p) => match adapter.as_mut() {
                    Some(a) => {
                        let t = match a.translate_shared(&p, None, |_| Vec::new()) {
                            Some(Encoded::Body(t) | Encoded::Frame(t)) => Some(t.to_vec()),
                            None => None,
                        };
                        while let Some(t) = a.pending() {
                            more.push(t.to_vec());
                        }
                        t
                    }
                    None => Some(p.body().to_vec()),
                },
                Out::Adapter(a) => {
                    adapter = Some(a);
                    continue;
                }
                Out::Group(_)
                | Out::Compression(_)
                | Out::Encryption(..)
                | Out::LegacyEncryption(_)
                | Out::Resume(_)
                | Out::State(_)
                | Out::Player(..)
                | Out::Playing(_)
                | Out::Wake => continue,
                Out::Close | Out::Detach(_) => break 'messages,
            };
            if let Some(body) = body
                && tx.send(body).await.is_err()
            {
                break 'messages;
            }
            for body in more {
                if tx.send(body).await.is_err() {
                    return;
                }
            }
        }
        // Nothing more queued: the end of a batch, for what the adapter holds back.
        if rx.is_empty()
            && let Some(a) = adapter.as_mut()
        {
            a.flush();
            let mut held = Vec::new();
            while let Some(t) = a.pending() {
                held.push(t.to_vec());
            }
            for body in held {
                if tx.send(body).await.is_err() {
                    return;
                }
            }
        }
    }
}
