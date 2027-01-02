use super::*;
use soulshale_protocol::tap::{Interceptor, Mask};

/// A peer that stops reading makes the write fail after the timeout instead of hanging;
/// one that reads gets everything.
#[test]
fn writes_give_up_without_progress() {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
    else {
        panic!("runtime");
    };
    rt.block_on(async {
        let timeout = Duration::from_millis(50);
        let (mut stalled, _peer) = tokio::io::duplex(64);
        let mut open_conn = Closing {
            queue: Arc::default(),
            deadline: None,
        };
        let r = write_bounded(&mut stalled, &[0; 4096], timeout, &mut open_conn).await;
        assert_eq!(r.map_err(|e| e.kind()), Err(std::io::ErrorKind::TimedOut));
        // A closed connection past its grace gives up even though the peer reads.
        let (mut reading, mut drain) = tokio::io::duplex(64);
        tokio::spawn(async move {
            let _ = tokio::io::copy(&mut drain, &mut tokio::io::sink()).await;
        });
        let queue = Arc::new(Queue::default());
        queue.close();
        let mut closed = Closing {
            queue,
            deadline: Some(std::time::Instant::now()),
        };
        let r = write_bounded(&mut reading, &[0; 4096], timeout, &mut closed).await;
        assert_eq!(r.map_err(|e| e.kind()), Err(std::io::ErrorKind::TimedOut));
        let (mut open, mut reader) = tokio::io::duplex(64);
        let read = tokio::spawn(async move {
            let mut all = Vec::new();
            let _ = tokio::io::AsyncReadExt::read_to_end(&mut reader, &mut all).await;
            all.len()
        });
        assert!(
            write_bounded(
                &mut open,
                &[0; 4096],
                Duration::from_secs(5),
                &mut open_conn
            )
            .await
            .is_ok()
        );
        drop(open);
        assert_eq!(read.await.ok(), Some(4096));
    });
}

/// Listeners on packet ids 7 (rewritten per receiver), 8 (cancelled per receiver) and 9
/// (rewritten per broadcast).
struct Listeners;

impl Interceptor for Listeners {
    fn broadcast(&self, _: State, id: i32, body: &[u8]) -> Verdict<Vec<u8>> {
        if id == 9 {
            Verdict::Replace([body, &[0xbb]].concat())
        } else {
            Verdict::Pass
        }
    }
    fn clientbound(&self, peer: Peer, state: State, id: i32, body: &[u8]) -> Verdict<Vec<u8>> {
        assert_eq!(state, State::Play);
        match id {
            7 => Verdict::Replace([body, &[u8::try_from(peer.player).unwrap_or(0)]].concat()),
            8 => Verdict::Drop,
            _ => Verdict::Pass,
        }
    }
    fn clientbound_around(
        &self,
        peer: Peer,
        state: State,
        id: i32,
        body: &[u8],
        around: &mut Around,
    ) -> Verdict<Vec<u8>> {
        if id == 4 {
            around.before.push(vec![1, 0xaa]);
            around.after.push(vec![2, 0xbb]);
        }
        self.clientbound(peer, state, id, body)
    }
    fn serverbound(&self, _: Peer, _: State, _: i32, _: &[u8]) -> Verdict<Vec<u8>> {
        Verdict::Pass
    }
}

fn tap(listen: bool) -> OutTap {
    let tap = Arc::new(PacketTap::new());
    tap.install(Arc::new(Listeners));
    if listen {
        let mut mask = Mask::default();
        mask.set(Stage::Receiver, State::Play, 4);
        mask.set(Stage::Receiver, State::Play, 7);
        mask.set(Stage::Receiver, State::Play, 8);
        mask.set(Stage::Broadcast, State::Play, 9);
        tap.store(&mask);
    }
    let mut out = OutTap::new(
        tap,
        Peer {
            connection: 1,
            ..Peer::default()
        },
    );
    let mut codec = Codec::default();
    assert!(out.filter(Out::State(State::Play), &mut codec).is_none());
    assert!(
        out.filter(Out::Player(3, ([127, 0, 0, 1], 1).into()), &mut codec)
            .is_none()
    );
    out
}

fn bodies(msg: Option<Out>) -> Vec<Vec<u8>> {
    let mut bodies = Vec::new();
    match msg {
        Some(Out::Body(body)) => bodies.push(body),
        Some(Out::Shared(packet)) => bodies.push(packet.body().to_vec()),
        Some(Out::Batch(frames, threshold, _)) => {
            let walked = for_each_body(&frames, threshold, |body| {
                bodies.push(body.to_vec());
                Ok(true)
            });
            assert!(walked.is_ok(), "{walked:?}");
        }
        Some(other) => panic!("unexpected {other:?}"),
        None => {}
    }
    bodies
}

fn batch(packets: &[Vec<u8>], threshold: Option<usize>) -> Vec<u8> {
    let mut codec = Codec::default();
    let mut frames = Vec::new();
    for body in packets {
        let framed = encode_frame(body, threshold, &mut codec, &mut frames);
        assert!(framed.is_ok(), "{framed:?}");
    }
    frames
}

#[test]
fn listeners_send_packets_around_a_packet() {
    let mut tap = tap(true);
    let mut codec = Codec::default();
    let around = [vec![1, 0xaa], vec![4, 1], vec![2, 0xbb]];
    assert_eq!(
        bodies(tap.filter(Out::Body(vec![4, 1]), &mut codec)),
        around
    );
    let shared = Arc::new(SharedPacket::new(vec![4, 1]));
    assert_eq!(bodies(tap.filter(Out::Shared(shared), &mut codec)), around);
    let frames = batch(&[vec![5, 1], vec![4, 1], vec![8, 1]], Some(256));
    assert_eq!(
        bodies(tap.filter(
            Out::Batch(frames, Some(256), BatchMark::UNKNOWN),
            &mut codec
        )),
        [vec![5, 1], vec![1, 0xaa], vec![4, 1], vec![2, 0xbb]]
    );
}

#[test]
fn without_listeners_messages_pass_untouched() {
    let mut tap = tap(false);
    let mut codec = Codec::default();
    let frames = batch(&[vec![7, 1], vec![8, 2]], Some(256));
    let Some(Out::Batch(same, Some(256), _)) = tap.filter(
        Out::Batch(frames.clone(), Some(256), BatchMark::UNKNOWN),
        &mut codec,
    ) else {
        panic!("the batch passes");
    };
    assert_eq!(same, frames);
    let shared = Arc::new(SharedPacket::new(vec![9, 1]));
    let Some(Out::Shared(same)) = tap.filter(Out::Shared(Arc::clone(&shared)), &mut codec) else {
        panic!("the shared packet passes");
    };
    assert!(Arc::ptr_eq(&same, &shared));
}

#[test]
fn listeners_rewrite_and_cancel_single_and_shared_packets() {
    let mut tap = tap(true);
    let mut codec = Codec::default();
    assert_eq!(
        bodies(tap.filter(Out::Body(vec![7, 1]), &mut codec)),
        [[7, 1, 3]]
    );
    assert!(tap.filter(Out::Body(vec![8, 1]), &mut codec).is_none());
    assert_eq!(
        bodies(tap.filter(Out::Body(vec![5, 1]), &mut codec)),
        [[5, 1]]
    );
    // A body of its own passes the broadcast stage here.
    assert_eq!(
        bodies(tap.filter(Out::Body(vec![9, 1]), &mut codec)),
        [[9, 1, 0xbb]]
    );
    // Packets a plugin sends past the listeners.
    assert!(matches!(
        tap.filter(Out::Untapped(vec![8, 1]), &mut codec),
        Some(Out::Untapped(_))
    ));
    // One for play goes out in play only.
    let mut playing = |state| {
        assert!(tap.filter(Out::State(state), &mut codec).is_none());
        tap.filter(Out::Playing(vec![8, 1]), &mut codec).is_some()
    };
    assert!(!playing(State::Configuration));
    assert!(playing(State::Play));

    // A broadcast: every receiver gets the one replacement.
    let shared = Arc::new(SharedPacket::new(vec![9, 1]));
    let Some(Out::Shared(first)) = tap.filter(Out::Shared(Arc::clone(&shared)), &mut codec) else {
        panic!("still a shared packet");
    };
    let Some(Out::Shared(second)) = tap.filter(Out::Shared(Arc::clone(&shared)), &mut codec) else {
        panic!("still a shared packet");
    };
    assert!(Arc::ptr_eq(&first, &second));
    assert_eq!(first.body(), [9, 1, 0xbb]);
    // Rewritten for this receiver: a copy of its own.
    let shared = Arc::new(SharedPacket::new(vec![7, 1]));
    assert!(matches!(
        tap.filter(Out::Shared(shared), &mut codec),
        Some(Out::Body(body)) if body == [7, 1, 3]
    ));
    let shared = Arc::new(SharedPacket::new(vec![8, 1]));
    assert!(tap.filter(Out::Shared(shared), &mut codec).is_none());
}

#[test]
fn batches_are_framed_anew_only_around_listened_packets() {
    let mut tap = tap(true);
    let mut codec = Codec::default();
    let big = [vec![5], vec![0x55; 600]].concat();
    for threshold in [None, Some(256)] {
        // No packet with a listener: the very same frames, also with a compressed one
        // (inflated to look inside, but not framed anew).
        let plain = batch(&[vec![5, 1], vec![6, 2]], threshold);
        let Some(Out::Batch(same, ..)) = tap.filter(
            Out::Batch(plain.clone(), threshold, BatchMark::UNKNOWN),
            &mut codec,
        ) else {
            panic!("the batch passes");
        };
        assert_eq!(same, plain);

        let mixed = batch(
            &[vec![5, 1], vec![7, 2], big.clone(), vec![8, 3], vec![6, 4]],
            threshold,
        );
        assert_eq!(
            bodies(tap.filter(Out::Batch(mixed, threshold, BatchMark::UNKNOWN), &mut codec)),
            [vec![5, 1], vec![7, 2, 3], big.clone(), vec![6, 4]]
        );
        // Everything cancelled: nothing is written.
        let cancelled = batch(&[vec![8, 1], vec![8, 2]], threshold);
        assert!(
            tap.filter(
                Out::Batch(cancelled, threshold, BatchMark::UNKNOWN),
                &mut codec
            )
            .is_none()
        );
    }
}

/// A virtual client that takes nothing reaches the outbound limit like a TCP client.
#[test]
fn an_idle_virtual_client_reaches_the_outbound_limit() {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
    else {
        panic!("runtime");
    };
    rt.block_on(async {
        let (out, rx) = Outbound::new(8 << 20, 1, None, Arc::default(), false);
        let (to_client, mut from_server) = crate::body_channel(4096, 8 << 20);
        let writer = tokio::spawn(virtual_writer(
            to_client,
            rx,
            out.sent_log(),
            Arc::new(PacketTap::new()),
            Peer::default(),
        ));
        let mut taken = 0;
        while taken < 100 && out.send_body(vec![0; 1 << 20]) {
            taken += 1;
            tokio::task::yield_now().await;
        }
        assert!(
            taken <= 17,
            "{taken} MiB held for a client that takes nothing"
        );
        assert!(out.close_cause().is_some());
        let mut got = 0;
        while from_server.recv().await.is_some() {
            got += 1;
        }
        assert_eq!(got, taken, "what was queued before still arrives");
        assert!(writer.await.is_ok());
    });
}

/// Many entities with large items shown in one tick do not close the connection, and small
/// packets still fit; without degrading they close it.
#[test]
fn large_items_shown_at_once_keep_the_connection() {
    let frame = |entity: i32| {
        encode_body(
            &soulshale_protocol::packets::play::clientbound::SetEntityData {
                entity_id: entity,
                items: soulshale_protocol::types::RawBytes(vec![7; 1_700_000]),
            },
        )
    };
    let (out, _rx) = Outbound::new(8 << 20, 1, None, Arc::default(), true);
    for entity in 0..20 {
        assert!(out.send_body(frame(entity)));
        assert!(out.send_body(vec![1, 2, 3]));
    }
    assert!(!out.is_closed());
    assert!(out.queued_bytes() <= 4 << 20);
    let mut batch = Vec::new();
    for entity in 0..6 {
        let mut codec = soulshale_protocol::compress::Codec::default();
        assert!(
            soulshale_protocol::frame::encode_frame(&frame(entity), None, &mut codec, &mut batch)
                .is_ok()
        );
    }
    assert!(out.send_batch(batch, None, BatchMark::UNKNOWN));
    assert!(!out.is_closed());
    let (out, _rx) = Outbound::new(8 << 20, 1, None, Arc::default(), false);
    assert!((0..20).any(|entity| !out.send_body(frame(entity))));
}

/// A listener that takes its time with every packet.
struct Slow;

impl Interceptor for Slow {
    fn broadcast(&self, _: State, _: i32, _: &[u8]) -> Verdict<Vec<u8>> {
        Verdict::Pass
    }
    fn clientbound(&self, _: Peer, _: State, _: i32, _: &[u8]) -> Verdict<Vec<u8>> {
        std::thread::sleep(Duration::from_millis(1));
        Verdict::Pass
    }
    fn serverbound(&self, _: Peer, _: State, _: i32, _: &[u8]) -> Verdict<Vec<u8>> {
        Verdict::Pass
    }
}

/// While a writer has many packets that take long, the other connections of its thread have their
/// turns; the packets arrive complete and in order.
#[test]
fn a_long_queue_leaves_turns_to_other_connections() {
    const PACKETS: u8 = 100;
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        panic!("runtime");
    };
    let ran = rt.block_on(async {
        let listener = soulshale_platform::net::listen(([127, 0, 0, 1], 0).into()).await?;
        let mut client =
            soulshale_platform::net::TcpStream::connect(listener.local_addr()?).await?;
        let (socket, _) = listener.accept().await?;
        let (_read, write) = socket.into_split();
        let tap = Arc::new(PacketTap::new());
        tap.install(Arc::new(Slow));
        let mut mask = Mask::default();
        mask.set(Stage::Receiver, State::Play, 4);
        tap.store(&mask);
        let limits = crate::limits::ConnectionLimits::new(1, 1);
        let guard = crate::limits::ConnectionLimiter::with_limits(limits)
            .admit([127, 0, 0, 1].into())
            .ok_or(std::io::ErrorKind::Other)?;
        let (out, rx) = Outbound::new(8 << 20, 1, None, Arc::default(), false);
        out.control(Out::State(State::Play));
        for n in 0..PACKETS {
            assert!(out.send_body(vec![4, n]));
        }
        let hold = Hold {
            slot: guard.slot(),
            write_timeout: Duration::from_secs(5),
            degrade: false,
        };
        let levels = compression::Levels {
            base: 6,
            auto: None,
        };
        let log = out.sent_log();
        let writer = tcp_writer(write, rx, levels, log, tap, Peer::default(), hold);
        tokio::spawn(writer);
        let turns = Arc::new(AtomicUsize::new(0));
        let other = Arc::clone(&turns);
        tokio::spawn(async move {
            loop {
                other.fetch_add(1, Ordering::Relaxed);
                tokio::task::yield_now().await;
            }
        });
        // Each frame: its length, the id and the number.
        let mut got = vec![0; usize::from(PACKETS) * 3];
        tokio::io::AsyncReadExt::read_exact(&mut client, &mut got).await?;
        let want: Vec<u8> = (0..PACKETS).flat_map(|n| [2, 4, n]).collect();
        assert_eq!(got, want);
        Ok::<_, std::io::Error>(turns.load(Ordering::Relaxed))
    });
    assert!(
        ran.is_ok_and(|turns| turns >= 20),
        "the writer kept its thread"
    );
}

/// A writer sends what it has when its turn is over, but no part of a batch of chunks.
#[test]
fn a_turn_does_not_end_inside_a_batch_of_chunks() {
    use soulshale_protocol::packets::play::clientbound::{ChunkBatchFinished, ChunkBatchStart};
    let Ok(rt) = tokio::runtime::Builder::new_current_thread().build() else {
        panic!("runtime");
    };
    rt.block_on(async {
        let long_ago = |turn: &mut Turn| {
            turn.began = turn
                .began
                .checked_sub(super::turn::TURN)
                .unwrap_or(turn.began);
        };
        let body = |id: i32| Out::Body(vec![u8::try_from(id).unwrap_or(u8::MAX)]);
        let mut turn = Turn::new();
        turn.note(&body(ChunkBatchStart::ID), false);
        long_ago(&mut turn);
        assert!(turn.goes_on().await);
        turn.note(&body(ChunkBatchFinished::ID), false);
        assert!(
            !turn.goes_on().await,
            "sent as soon as the batch is complete"
        );
        turn.begin();
        long_ago(&mut turn);
        assert!(!turn.goes_on().await);
    });
}

/// The bytes of a connection's writer for `sends`, with the small packets merged or not; before
/// the last of them the writer has written the first.
fn wire(merge: bool, sends: impl Fn(&Outbound, usize)) -> std::io::Result<Vec<u8>> {
    const ROUNDS: usize = 3;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(async {
        let listener = soulshale_platform::net::listen(([127, 0, 0, 1], 0).into()).await?;
        let mut client =
            soulshale_platform::net::TcpStream::connect(listener.local_addr()?).await?;
        let (socket, _) = listener.accept().await?;
        let (_read, write) = socket.into_split();
        let tap = Arc::new(PacketTap::new());
        if !merge {
            // A listener of a packet that is not sent.
            let mut mask = Mask::default();
            mask.set(Stage::Receiver, State::Play, 100);
            tap.install(Arc::new(Slow));
            tap.store(&mask);
        }
        let limits = crate::limits::ConnectionLimits::new(1, 1);
        let guard = crate::limits::ConnectionLimiter::with_limits(limits)
            .admit([127, 0, 0, 1].into())
            .ok_or(std::io::ErrorKind::Other)?;
        let (out, rx) = Outbound::new(8 << 20, 1, None, Arc::default(), false);
        let hold = Hold {
            slot: guard.slot(),
            write_timeout: Duration::from_secs(5),
            degrade: false,
        };
        let levels = compression::Levels {
            base: 6,
            auto: None,
        };
        let log = out.sent_log();
        tokio::spawn(tcp_writer(
            write,
            rx,
            levels,
            log,
            tap,
            Peer::default(),
            hold,
        ));
        out.control(Out::State(State::Play));
        out.control(Out::Compression(64));
        let mut got = Vec::new();
        for round in 0..ROUNDS {
            sends(&out, round);
            out.flush();
            tokio::time::sleep(Duration::from_millis(20)).await;
            assert_eq!(out.queued_bytes(), 0);
        }
        out.close();
        tokio::io::AsyncReadExt::read_to_end(&mut client, &mut got).await?;
        Ok::<_, std::io::Error>(got)
    })
}

/// Merged small packets are the same bytes in the same order as the packets one by one, between
/// larger ones, batches and the packets of a batch of chunks.
#[test]
fn merged_packets_are_the_same_bytes() {
    let sends = |out: &Outbound, round: usize| {
        let other = out.clone();
        for n in 0..200usize {
            let len = (n * 37 + round) % 90 + 2;
            let body: Vec<u8> = (0..len)
                .map(|i| {
                    if i % 2 == 0 {
                        u8::try_from(i * n % 128).unwrap_or(0)
                    } else {
                        5
                    }
                })
                .collect();
            let sent = match n % 7 {
                0 if body.len() < 64 => {
                    let mut frames = Vec::new();
                    for body in [&body, &body] {
                        soulshale_protocol::frame::small_frame(body, true, &mut frames);
                    }
                    out.send_small_frames(&frames, 2, Some(64))
                        .unwrap_or_else(|| {
                            out.send_body(body.clone()) && out.send_body(body.clone())
                        })
                }
                0..3 => out.send_shared(&Arc::new(SharedPacket::new(body))),
                3 | 4 => other.send_body(body),
                5 => out.send_untapped(body),
                _ => {
                    let mut frames = Vec::new();
                    let framed = encode_frame(&body, Some(64), &mut Codec::default(), &mut frames);
                    framed.is_ok() && out.send_batch(frames, Some(64), BatchMark::UNKNOWN)
                }
            };
            assert!(sent);
        }
    };
    let (merged, single) = (wire(true, sends), wire(false, sends));
    let Ok((merged, single)) = merged.and_then(|m| Ok((m, single?))) else {
        panic!("sockets");
    };
    assert!(merged.len() > 10_000);
    assert_eq!(merged, single);
}

/// Runs do not reach over the end of a play session, and what an ended session sent is dropped.
#[test]
fn a_run_belongs_to_one_session() {
    let (out, mut rx) = Outbound::new(8 << 20, 1, None, Arc::default(), false);
    rx.rx
        .merge(Some(Framing(None)), &Arc::new(PacketTap::new()));
    let (world, _session) = out.session(1, Arc::default());
    assert!(world.send_body(vec![1, 1]) && world.send_body(vec![1, 2]));
    assert!(out.send_body(vec![1, 3]));
    let mut taken = Vec::new();
    while let Ok(Out::Run(run, None, _)) = rx.try_recv() {
        rx.rx.queue().written(run.len());
        taken.push(run);
    }
    assert_eq!(taken, [vec![2, 1, 1, 2, 1, 2], vec![2, 1, 3]]);
    assert_eq!(out.queued_bytes(), 0);
    world.start_configuration();
    assert!(!world.send_body(vec![1, 4]));
}

/// Packets that wait for a listener's turn with the server thread for too long hold up the next
/// tick until they are written; those of a client that reads slowly do not.
#[test]
fn late_packets_of_listeners_are_noted() {
    let behind = Arc::<Behind>::default();
    let (out, mut rx) = Outbound::new(8 << 20, 1, None, Arc::clone(&behind), false);
    let wait = || {
        out.flush();
        std::thread::sleep(Duration::from_millis(110));
        out.flush();
        behind.take()
    };
    assert!(out.send_body(vec![1; 300]));
    assert!(wait().is_over(), "no listener waited");
    rx.flushes.note_waited(&mut true);
    let mut late = wait();
    assert!(!late.is_over());
    assert!(out.send_body(vec![2; 300]));
    let Ok(msg) = rx.try_recv() else {
        panic!("nothing queued");
    };
    rx.rx.queue().written(msg.queued());
    assert!(late.is_over(), "newer packets do not count");
    rx.congested.store(true, Ordering::Relaxed);
    assert!(wait().is_over(), "the client reads too slowly");
}

/// The sent log reads a long run from a place near its end and finds the same last packets (none
/// of them a mark around a batch of chunks, which would end the run).
#[test]
fn a_long_run_is_logged_from_its_tail() {
    let (out, mut rx) = Outbound::new(8 << 20, 1, None, Arc::default(), false);
    rx.rx
        .merge(Some(Framing(None)), &Arc::new(PacketTap::new()));
    let (log, single) = (SentLog::new(), SentLog::new());
    for n in 0..400u16 {
        let body = vec![u8::try_from(n % 60 + 40).unwrap_or(0); usize::from(n % 50) + 1];
        single.body(0, &body);
        if n % 90 < 60 {
            assert!(out.send_body(body));
        } else {
            let mut frame = Vec::new();
            soulshale_protocol::frame::small_frame(&body, false, &mut frame);
            assert_eq!(out.send_small_frames(&frame, 1, None), Some(true));
        }
    }
    let Ok(msg) = rx.try_recv() else {
        panic!("no run");
    };
    assert!(matches!(&msg, Out::Run(_, _, tail) if tail.packets == 400 && tail.skipped >= 200));
    record(&log, 0, &msg);
    assert_eq!(log.written(), single.written());
    let all = |log: &SentLog| log.summary(usize::MAX, usize::MAX);
    assert_eq!(all(&log), all(&single));
}

/// What a client reads of the packets `send` queues, with compression from `threshold` on.
fn written(
    threshold: Option<i32>,
    tap: Arc<PacketTap>,
    send: impl FnOnce(&Outbound),
) -> std::io::Result<Vec<u8>> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(async {
        let listener = soulshale_platform::net::listen(([127, 0, 0, 1], 0).into()).await?;
        let mut client =
            soulshale_platform::net::TcpStream::connect(listener.local_addr()?).await?;
        let (socket, _) = listener.accept().await?;
        let (_read, write) = socket.into_split();
        let limits = crate::limits::ConnectionLimits::new(1, 1);
        let guard = crate::limits::ConnectionLimiter::with_limits(limits)
            .admit([127, 0, 0, 1].into())
            .ok_or(std::io::ErrorKind::Other)?;
        let (out, rx) = Outbound::new(8 << 20, 1, None, Arc::default(), false);
        out.control(Out::State(State::Play));
        if let Some(threshold) = threshold {
            out.control(Out::Compression(threshold));
        }
        out.control(Out::Encryption([3; 16], [5; 16]));
        send(&out);
        out.close();
        let hold = Hold {
            slot: guard.slot(),
            write_timeout: Duration::from_secs(5),
            degrade: false,
        };
        let levels = compression::Levels {
            base: 6,
            auto: None,
        };
        let log = out.sent_log();
        let left = Arc::clone(rx.rx.queue());
        let writer = tcp_writer(write, rx, levels, log, tap, Peer::default(), hold);
        tokio::spawn(writer);
        let mut got = Vec::new();
        tokio::io::AsyncReadExt::read_to_end(&mut client, &mut got).await?;
        assert_eq!(left.bytes(), 0, "every byte is counted back");
        Ok(got)
    })
}

/// A group of packets is the same on the wire as its packets one by one: framed, compressed and
/// encrypted, for every receiver, in its place among the others, with packet listeners and with a
/// packet too large to be joined.
#[test]
fn a_group_is_written_like_its_packets() {
    let packet =
        |id: u8, len: usize| Arc::new(SharedPacket::new([vec![id], vec![9; len]].concat()));
    let small = vec![packet(7, 3), packet(8, 700), packet(4, 0), packet(4, 20)];
    let large = vec![packet(4, 10), packet(4, 6000), packet(4, 1)];
    for (packets, listened) in [(&small, false), (&small, true), (&large, false)] {
        let tap = || {
            let tap = Arc::new(PacketTap::new());
            if listened {
                tap.install(Arc::new(Listeners));
                let mut mask = Mask::default();
                mask.set(Stage::Receiver, State::Play, 7);
                mask.set(Stage::Receiver, State::Play, 8);
                tap.store(&mask);
            }
            tap
        };
        let group = SharedGroup::new(packets);
        for threshold in [None, Some(64), Some(64), None] {
            let apart = written(threshold, tap(), |out| {
                assert!(out.send_body(vec![4, 1]));
                assert!(packets.iter().all(|p| {
                    // Not the frame another threshold left in the packet.
                    out.send_shared(&Arc::new(SharedPacket::new(p.body().to_vec())))
                }));
                assert!(out.send_body(vec![4, 2]));
            });
            let together = written(threshold, tap(), |out| {
                assert!(out.send_body(vec![4, 1]));
                assert!(out.send_group(&group));
                assert!(out.send_body(vec![4, 2]));
            });
            let (Ok(apart), Ok(together)) = (apart, together) else {
                panic!("the connection failed");
            };
            assert!(apart.len() > 8);
            assert_eq!(together, apart, "{threshold:?} {listened}");
        }
    }
}

/// A group is one message of the queue, also with a packet too large to be joined: nothing
/// another thread sends gets between its packets.
#[test]
fn a_group_is_one_message_of_the_queue() {
    let packets = [10, 6000, 1].map(|len| Arc::new(SharedPacket::new(vec![4; len])));
    let (out, mut rx) = Outbound::new(8 << 20, 1, None, Arc::default(), false);
    assert!(out.send_group(&SharedGroup::new(&packets)));
    assert!(matches!(rx.try_recv(), Ok(Out::Group(g)) if g.packets().len() == 3));
    assert!(rx.try_recv().is_err());
}
