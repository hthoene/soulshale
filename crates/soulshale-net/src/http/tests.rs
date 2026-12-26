use std::io::{Read, Write};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};
use std::time::Duration;

use super::{
    HttpError, HttpEvent, HttpHandlers, HttpPlugins, HttpTaker, MAX_BUFFERED, MAX_TAKEN_PER_IP,
};
use crate::limits::{IpNet, Via};
use crate::{ConfigurationData, HttpSender, NetConfig, Network, StatusInfo};

const PLUGIN: u32 = 3;
const HEAD: &[u8] = b"GET /pack.zip HTTP/1.1\r\nHost: localhost\r\n\r\n";
/// A handshake for the status and the status request.
const STATUS: &[u8] = &[7, 0, 1, 1, b'a', 0x63, 0xdd, 1, 1, 0];
const ANSWER: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";

/// A handler that takes or declines every request, answering it while it is asked.
#[derive(Default)]
struct Recorder {
    take: bool,
    answer: bool,
    close: bool,
    plugins: OnceLock<Weak<HttpPlugins>>,
    seen: Mutex<Vec<(String, Vec<u8>)>>,
    tls: Mutex<Vec<bool>>,
}

impl Recorder {
    fn seen(&self) -> Vec<(String, Vec<u8>)> {
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn tls_flags(&self) -> Vec<bool> {
        self.tls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn note(&self, what: &str, data: &[u8], tls: bool) {
        self.seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((what.to_owned(), data.to_vec()));
        self.tls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(tls);
    }
}

impl HttpHandlers for Recorder {
    fn request(
        &self,
        connection: u64,
        _address: SocketAddr,
        head: &[u8],
        tls: bool,
        ask: &mut dyn FnMut(u32),
    ) -> Option<HttpTaker> {
        ask(PLUGIN);
        self.note("Request", head, tls);
        let plugins = self.plugins.get().and_then(Weak::upgrade).expect("plugins");
        if self.answer {
            assert_eq!(plugins.write(PLUGIN, connection, ANSWER), Ok(()));
        }
        if self.close {
            assert_eq!(plugins.close(PLUGIN, connection), Ok(()));
        }
        self.take.then_some(HttpTaker {
            plugin: PLUGIN,
            handler: 1,
        })
    }

    fn event(
        &self,
        _taker: HttpTaker,
        event: HttpEvent,
        _connection: u64,
        _address: SocketAddr,
        data: &[u8],
        tls: bool,
    ) {
        self.note(&format!("{event:?}"), data, tls);
    }
}

fn start(
    recorder: &Arc<Recorder>,
    wanted: bool,
    nethernet: Option<HttpSender>,
) -> (Network, Arc<HttpPlugins>) {
    let plugins = Arc::new(HttpPlugins::default());
    let network = start_with_tls(recorder, &plugins, nethernet, None, 1024);
    plugins.set_wanted(wanted);
    (network, plugins)
}

/// Starts a network of `max` Java connections with `plugins`, which look for HTTP requests.
fn start_with(
    recorder: &Arc<Recorder>,
    plugins: &Arc<HttpPlugins>,
    nethernet: Option<HttpSender>,
    max: usize,
) -> Network {
    start_with_tls(recorder, plugins, nethernet, None, max)
}

/// Starts a network of `max` Java connections with `plugins` and optional TLS termination.
fn start_with_tls(
    recorder: &Arc<Recorder>,
    plugins: &Arc<HttpPlugins>,
    nethernet: Option<HttpSender>,
    http_tls: Option<super::tls::HttpTls>,
    max: usize,
) -> Network {
    let shared = super::tls::SharedHttpTls::default();
    shared.set(http_tls);
    let _ = recorder.plugins.set(Arc::downgrade(plugins));
    plugins.install(Arc::<Recorder>::clone(recorder));
    plugins.set_wanted(true);
    let config = NetConfig {
        bind: ([127, 0, 0, 1], 0).into(),
        http: nethernet,
        http_tls: shared,
        http_plugins: Some(Arc::clone(plugins)),
        max_connections: max,
        status_timeout: Duration::from_millis(500),
        ..NetConfig::default()
    };
    let tags = soulshale_protocol::packets::configuration::clientbound::UpdateTags {
        registries: Vec::new(),
    };
    let configuration = ConfigurationData::new(Vec::new(), Vec::new(), &[], &[], &tags);
    let (network, _arrivals) =
        Network::start(config, &StatusInfo::default(), configuration, None).expect("start");
    network
}

/// Connects, sends `bytes` and reads until the server closes.
fn exchange(network: &Network, bytes: &[u8]) -> Vec<u8> {
    let mut client = std::net::TcpStream::connect(network.local_addr()).expect("connect");
    client
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("timeout");
    client.write_all(bytes).expect("send");
    let mut got = Vec::new();
    let _ = client.read_to_end(&mut got);
    got
}

/// Without a handler the game port does not look for HTTP: a request is read as Minecraft
/// (and closed by its decoder) and no handler hears of it; the server list still answers.
#[test]
fn without_a_handler_http_is_read_as_minecraft() {
    let recorder = Arc::new(Recorder {
        take: true,
        ..Recorder::default()
    });
    let (network, _plugins) = start(&recorder, false, None);
    assert_eq!(exchange(&network, HEAD), b"");
    // A status request is answered.
    let mut client = std::net::TcpStream::connect(network.local_addr()).expect("connect");
    client
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("timeout");
    client.write_all(STATUS).expect("send");
    let mut status = [0u8; 256];
    let n = client.read(&mut status).expect("status");
    assert!(
        status
            .get(..n)
            .is_some_and(|s| s.windows(9).any(|w| w == b"\"version\"")),
        "{:?}",
        status.get(..n)
    );
    assert_eq!(recorder.seen().len(), 0);
    network.shutdown();
}

/// A handler takes a request and answers it while it is asked; bytes that came with the head
/// are its first data.
#[test]
fn a_taken_request_is_answered() {
    let recorder = Arc::new(Recorder {
        take: true,
        answer: true,
        close: true,
        ..Recorder::default()
    });
    let (network, plugins) = start(&recorder, true, None);
    let sent = [HEAD, b"body"].concat();
    assert_eq!(exchange(&network, &sent), ANSWER);
    let seen = wait_for(&recorder, 3);
    assert_eq!(
        seen,
        [
            ("Request".to_owned(), HEAD.to_vec()),
            ("Data".to_owned(), b"body".to_vec()),
            ("Closed".to_owned(), Vec::new()),
        ]
    );
    assert_eq!(recorder.tls_flags(), [false, false, false]);
    assert_eq!(plugins.open(), 0);
    network.shutdown();
}

/// A declined request goes to `NetherNet` with what was read; what the handler wrote while it
/// was asked is dropped.
#[test]
fn a_declined_request_goes_to_nethernet_with_its_head() {
    let recorder = Arc::new(Recorder {
        answer: true,
        ..Recorder::default()
    });
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let (network, plugins) = start(&recorder, true, Some(tx));
    let mut client = std::net::TcpStream::connect(network.local_addr()).expect("connect");
    client.write_all(HEAD).expect("send");
    let (handed, _, read) = rx.blocking_recv().expect("handed over");
    assert_eq!(read, HEAD);
    drop(handed);
    client
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("timeout");
    let mut got = Vec::new();
    let _ = client.read_to_end(&mut got);
    assert_eq!(got, b"", "{got:?}");
    assert_eq!(recorder.seen().len(), 1);
    assert_eq!(plugins.open(), 0);
    network.shutdown();
}

/// Without `NetherNet` a declined request is closed, as Minecraft's decoder closes it.
#[test]
fn a_declined_request_is_closed() {
    let recorder = Arc::new(Recorder {
        answer: true,
        ..Recorder::default()
    });
    let (network, _plugins) = start(&recorder, true, None);
    assert_eq!(exchange(&network, HEAD), b"");
    assert_eq!(recorder.seen().len(), 1);
    network.shutdown();
}

/// A head over the limit is answered with 431 before any handler sees it.
#[test]
fn a_long_head_is_refused() {
    let recorder = Arc::new(Recorder {
        take: true,
        ..Recorder::default()
    });
    let (network, _plugins) = start(&recorder, true, None);
    let mut long = b"GET /".to_vec();
    long.resize(super::MAX_HEAD + 100, b'a');
    let got = exchange(&network, &long);
    assert!(got.starts_with(b"HTTP/1.1 431 "), "{got:?}");
    assert_eq!(recorder.seen().len(), 0);
    network.shutdown();
}

/// A head that does not end within the handshake timeout is closed without a handler.
#[test]
fn a_slow_head_is_closed() {
    let recorder = Arc::new(Recorder {
        take: true,
        ..Recorder::default()
    });
    let (network, _plugins) = start(&recorder, true, None);
    let started = std::time::Instant::now();
    assert_eq!(exchange(&network, b"GET / HTTP/1.1\r\n"), b"");
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(recorder.seen().len(), 0);
    network.shutdown();
}

/// Unloading a plugin closes its connections without further events.
#[test]
fn unloading_the_plugin_closes_its_connections() {
    let recorder = Arc::new(Recorder {
        take: true,
        ..Recorder::default()
    });
    let (network, plugins) = start(&recorder, true, None);
    let mut client = std::net::TcpStream::connect(network.local_addr()).expect("connect");
    client.write_all(HEAD).expect("send");
    wait_for(&recorder, 1);
    let connection = (0..64)
        .find(|c| plugins.write(PLUGIN, *c, b"").is_ok())
        .expect("taken connection");
    assert_eq!(
        plugins.write(PLUGIN + 1, connection, b"x"),
        Err(HttpError::NotFound)
    );
    assert_eq!(
        plugins.write(PLUGIN, connection, &vec![0; MAX_BUFFERED + 1]),
        Err(HttpError::TooLong)
    );
    plugins.drop_plugin(PLUGIN);
    client
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("timeout");
    let mut got = Vec::new();
    let _ = client.read_to_end(&mut got);
    assert_eq!(got, b"");
    for _ in 0..200 {
        if plugins.open() == 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(plugins.open(), 0);
    assert_eq!(recorder.seen().len(), 1, "no event after the unload");
    network.shutdown();
}

/// Taken connections leave the Java connections' limits and have a pool of their own.
#[test]
fn taken_connections_leave_room_for_players() {
    let recorder = Arc::new(Recorder {
        take: true,
        ..Recorder::default()
    });
    let plugins = Arc::new(HttpPlugins::with_room(3));
    let network = start_with(&recorder, &plugins, None, 2);
    let mut held = Vec::new();
    for n in 1..=3 {
        let mut client = std::net::TcpStream::connect(network.local_addr()).expect("connect");
        client.write_all(HEAD).expect("send");
        assert_eq!(wait_for(&recorder, n).len(), n);
        held.push(client);
    }
    // One more finds the pool full; a player still gets in.
    assert_eq!(exchange(&network, HEAD), b"");
    assert_eq!(recorder.seen().len(), 3);
    let mut client = std::net::TcpStream::connect(network.local_addr()).expect("connect");
    client
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("timeout");
    client.write_all(STATUS).expect("send");
    assert!(client.read(&mut [0u8; 256]).expect("status") > 0);
    network.shutdown();
}

/// The visitors behind a trusted proxy share its address: only the total limits them.
#[test]
fn trusted_proxies_are_exempt_from_the_limit_per_address() {
    let max = 32;
    let plugins = Arc::new(HttpPlugins::with_room(max));
    let config = NetConfig {
        bind: ([127, 0, 0, 1], 0).into(),
        http_plugins: Some(Arc::clone(&plugins)),
        trusted_proxies: IpNet::parse("10.0.0.0/8").into_iter().collect(),
        ..NetConfig::default()
    };
    let tags = soulshale_protocol::packets::configuration::clientbound::UpdateTags {
        registries: Vec::new(),
    };
    let configuration = ConfigurationData::new(Vec::new(), Vec::new(), &[], &[], &tags);
    let (network, _arrivals) =
        Network::start(config, &StatusInfo::default(), configuration, None).expect("start");
    let take = |ip: [u8; 4], n: usize| -> Vec<_> {
        (0..n)
            .map_while(|_| plugins.taken.admit_via(ip.into(), Via::Socket))
            .collect()
    };
    let per_ip = usize::try_from(MAX_TAKEN_PER_IP).expect("limit");
    let other = take([192, 0, 2, 1], per_ip + 1);
    assert_eq!(other.len(), per_ip, "any other address");
    drop(other);
    assert_eq!(take([127, 0, 0, 1], per_ip + 1).len(), per_ip + 1);
    assert_eq!(take([10, 0, 0, 1], max + 1).len(), max, "the total holds");
    network.shutdown();
}

/// A connection that sends nothing, or only the first byte of a request, is closed at the
/// handshake timeout, not at twice that.
#[test]
fn a_silent_connection_has_one_deadline() {
    let recorder = Arc::new(Recorder::default());
    let (network, _plugins) = start(&recorder, true, None);
    for bytes in [&b""[..], b"G"] {
        let started = std::time::Instant::now();
        assert_eq!(exchange(&network, bytes), b"");
        let took = started.elapsed();
        assert!(took < Duration::from_millis(950), "{took:?}");
    }
    network.shutdown();
}

/// A client that takes an answer only byte by byte is closed.
#[tokio::test]
async fn a_client_that_hardly_reads_is_closed() {
    use tokio::io::AsyncReadExt;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let address = listener.local_addr().expect("address");
    let connected = tokio::net::TcpStream::connect(address)
        .await
        .expect("connect");
    let (server, _) = listener.accept().await.expect("accept");
    let idle = Duration::from_millis(300);
    let conn = super::HttpConn::new();
    conn.out().queue.push_back(vec![0; MAX_BUFFERED * 8]);
    let reader = async {
        let (mut client, mut byte) = (connected, [0u8; 1]);
        loop {
            tokio::time::sleep(idle / 4).await;
            if client.read(&mut byte).await.is_err() {
                break;
            }
        }
    };
    tokio::select! {
        dropped = super::run(&conn, server, b"", idle, &|_, _| {}) => assert!(!dropped),
        () = reader => panic!("the reader ends only with the connection"),
        () = tokio::time::sleep(Duration::from_secs(10)) => panic!("the connection stays open"),
    }
}

/// The events seen once there are `n`.
fn wait_for(recorder: &Recorder, n: usize) -> Vec<(String, Vec<u8>)> {
    for _ in 0..400 {
        let seen = recorder.seen();
        if seen.len() >= n {
            return seen;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    recorder.seen()
}

fn to_pem(label: &str, der: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut b64 = String::with_capacity(der.len().div_ceil(3).saturating_mul(4));
    for chunk in der.chunks(3) {
        let a = usize::from(*chunk.first().unwrap_or(&0));
        let b = usize::from(*chunk.get(1).unwrap_or(&0));
        let c = usize::from(*chunk.get(2).unwrap_or(&0));
        let triple = (a << 16) | (b << 8) | c;
        let idx = |shift: usize| (triple >> shift) & 0x3f;
        let push = |out: &mut String, i: usize| {
            if let Some(ch) = TABLE.get(i) {
                out.push(char::from(*ch));
            }
        };
        push(&mut b64, idx(18));
        push(&mut b64, idx(12));
        if chunk.len() > 1 {
            push(&mut b64, idx(6));
        } else {
            b64.push('=');
        }
        if chunk.len() > 2 {
            push(&mut b64, idx(0));
        } else {
            b64.push('=');
        }
    }
    let mut out = format!("-----BEGIN {label}-----\n");
    for line in b64.as_bytes().chunks(64) {
        if let Ok(text) = std::str::from_utf8(line) {
            out.push_str(text);
            out.push('\n');
        }
    }
    out.push_str("-----END ");
    out.push_str(label);
    out.push_str("-----\n");
    out
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt")
}

/// Builds a self-signed TLS acceptor and matching client connector for localhost tests.
#[allow(
    deprecated,
    reason = "newer rustls deprecates the ring provider for lacking post-quantum key exchange"
)]
fn test_tls_pair() -> (super::tls::HttpTls, tokio_rustls::TlsConnector) {
    use tokio_rustls::rustls;
    use tokio_rustls::rustls::pki_types::CertificateDer;
    use tokio_rustls::rustls::pki_types::pem::PemObject;

    let pair = rcgen::generate_simple_self_signed(vec!["localhost".into()]).expect("self-signed");
    let cert_pem = to_pem("CERTIFICATE", pair.cert.der());
    let key_pem = to_pem("PRIVATE KEY", &pair.signing_key.serialize_der());
    let server_tls =
        super::tls::HttpTls::from_pem_slices(cert_pem.as_bytes(), key_pem.as_bytes()).expect("tls");
    let cert_der = CertificateDer::from_pem_slice(cert_pem.as_bytes()).expect("cert der");
    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert_der).expect("add root");
    let client_cfg = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .expect("versions")
    .with_root_certificates(roots)
    .with_no_client_auth();
    (
        server_tls,
        tokio_rustls::TlsConnector::from(Arc::new(client_cfg)),
    )
}

async fn tls_exchange(
    addr: SocketAddr,
    connector: tokio_rustls::TlsConnector,
    bytes: &[u8],
) -> Vec<u8> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_rustls::rustls::pki_types::ServerName;

    let tcp = tokio::net::TcpStream::connect(addr).await.expect("connect");
    let name = ServerName::try_from("localhost").expect("server name");
    let mut tls = connector.connect(name, tcp).await.expect("tls handshake");
    tls.write_all(bytes).await.expect("send");
    let mut got = Vec::new();
    tls.read_to_end(&mut got).await.expect("clean tls eof");
    got
}

/// A TLS HTTP request is decrypted, marked with `tls = true` on every event, and answered over TLS.
#[test]
fn a_taken_tls_request_is_answered() {
    let (server_tls, connector) = test_tls_pair();
    let recorder = Arc::new(Recorder {
        take: true,
        answer: true,
        close: true,
        ..Recorder::default()
    });
    let plugins = Arc::new(HttpPlugins::default());
    let network = start_with_tls(&recorder, &plugins, None, Some(server_tls), 1024);
    let sent = [HEAD, b"body"].concat();
    let rt = runtime();
    let got = rt
        .block_on(async {
            tokio::time::timeout(
                Duration::from_secs(10),
                tls_exchange(network.local_addr(), connector, &sent),
            )
            .await
        })
        .expect("timeout");
    assert_eq!(got, ANSWER);
    let seen = wait_for(&recorder, 3);
    assert_eq!(
        seen,
        [
            ("Request".to_owned(), HEAD.to_vec()),
            ("Data".to_owned(), b"body".to_vec()),
            ("Closed".to_owned(), Vec::new()),
        ]
    );
    assert_eq!(recorder.tls_flags(), [true, true, true]);
    assert_eq!(plugins.open(), 0);
    network.shutdown();
}

/// A declined TLS request closes cleanly and is never handed to plaintext `NetherNet`.
#[test]
fn a_declined_tls_request_closes_without_nethernet() {
    let (server_tls, connector) = test_tls_pair();
    let recorder = Arc::new(Recorder {
        answer: true,
        ..Recorder::default()
    });
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let plugins = Arc::new(HttpPlugins::default());
    let network = start_with_tls(&recorder, &plugins, Some(tx), Some(server_tls), 1024);
    let rt = runtime();
    let got = rt
        .block_on(async {
            tokio::time::timeout(
                Duration::from_secs(10),
                tls_exchange(network.local_addr(), connector, HEAD),
            )
            .await
        })
        .expect("timeout");
    assert_eq!(got, b"");
    assert!(rx.try_recv().is_err(), "TLS must not go to NetherNet");
    assert_eq!(recorder.seen().len(), 1);
    assert_eq!(recorder.tls_flags(), [true]);
    assert_eq!(plugins.open(), 0);
    network.shutdown();
}

/// Without handlers, TLS `ClientHello` is left to Minecraft even when TLS certs are configured.
#[test]
fn tls_is_ignored_without_handlers() {
    let (server_tls, _connector) = test_tls_pair();
    let recorder = Arc::new(Recorder {
        take: true,
        ..Recorder::default()
    });
    let plugins = Arc::new(HttpPlugins::default());
    let network = start_with_tls(&recorder, &plugins, None, Some(server_tls), 1024);
    plugins.set_wanted(false);
    assert_eq!(
        exchange(&network, &[0x16, 0x03, 0x01, 0x00, 0x05, 1, 2, 3, 4, 5]),
        b""
    );
    assert_eq!(recorder.seen().len(), 0);
    network.shutdown();
}

/// A malformed TLS `ClientHello` closes cleanly and releases its Java connection slot.
#[test]
fn invalid_tls_handshake_closes_without_leaking_slots() {
    let (server_tls, _connector) = test_tls_pair();
    let recorder = Arc::new(Recorder {
        take: true,
        ..Recorder::default()
    });
    let plugins = Arc::new(HttpPlugins::default());
    let network = start_with_tls(&recorder, &plugins, None, Some(server_tls), 1);
    assert_eq!(
        exchange(
            &network,
            &[0x16, 0x03, 0x01, 0x00, 0x05, 0xff, 0xff, 0xff, 0xff, 0xff]
        ),
        b""
    );
    assert_eq!(recorder.seen().len(), 0);
    let mut client = std::net::TcpStream::connect(network.local_addr()).expect("connect");
    client
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("timeout");
    client.write_all(STATUS).expect("send");
    let mut status = [0u8; 256];
    let n = client.read(&mut status).expect("status");
    assert!(
        status
            .get(..n)
            .is_some_and(|s| s.windows(9).any(|w| w == b"\"version\"")),
        "{:?}",
        status.get(..n)
    );
    network.shutdown();
}

/// Empty, malformed, or mismatched PEM inputs are rejected cleanly.
#[test]
fn invalid_or_empty_pem_is_rejected() {
    let pair_a = rcgen::generate_simple_self_signed(vec!["a.example".into()]).expect("a");
    let pair_b = rcgen::generate_simple_self_signed(vec!["b.example".into()]).expect("b");
    let cert_a = to_pem("CERTIFICATE", pair_a.cert.der());
    let key_a = to_pem("PRIVATE KEY", &pair_a.signing_key.serialize_der());
    let key_b = to_pem("PRIVATE KEY", &pair_b.signing_key.serialize_der());
    assert!(super::tls::HttpTls::from_pem_slices(b"", b"").is_err());
    assert!(super::tls::HttpTls::from_pem_slices(b"not a cert", key_a.as_bytes()).is_err());
    assert!(super::tls::HttpTls::from_pem_slices(cert_a.as_bytes(), b"not a key").is_err());
    assert!(super::tls::HttpTls::from_pem_slices(cert_a.as_bytes(), key_b.as_bytes()).is_err());
    // A key on a single line, in either file: the error does not repeat it.
    let one_line = "-----BEGIN PRIVATE KEY----- MIIEvQ";
    for (cert, key) in [(cert_a.as_str(), one_line), (one_line, key_a.as_str())] {
        let error = super::tls::HttpTls::from_pem_slices(cert.as_bytes(), key.as_bytes())
            .expect_err("not PEM");
        assert!(
            !error.contains("MIIEvQ") && !error.contains("77, 73, 73"),
            "{error}"
        );
    }
}

/// `HttpTls::load_pem` loads valid PEM files from disk and rejects directories or oversized files.
#[test]
fn load_pem_reads_files_and_rejects_oversized_or_dir() {
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let dir = std::env::temp_dir().join(format!("soulshale-net-tls-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let _cleanup = Cleanup(dir.clone());

    let pair = rcgen::generate_simple_self_signed(vec!["localhost".into()]).expect("self-signed");
    let cert_path = dir.join("fullchain.pem");
    let key_path = dir.join("privkey.pem");
    let big_path = dir.join("big.pem");
    std::fs::write(&cert_path, to_pem("CERTIFICATE", pair.cert.der())).expect("write cert");
    std::fs::write(
        &key_path,
        to_pem("PRIVATE KEY", &pair.signing_key.serialize_der()),
    )
    .expect("write key");
    std::fs::write(
        &big_path,
        vec![b'a'; usize::try_from(super::tls::MAX_PEM_BYTES).unwrap() + 1],
    )
    .expect("write big");

    assert!(super::tls::HttpTls::load_pem(&cert_path, &key_path).is_ok());
    assert!(super::tls::HttpTls::load_pem(&dir, &key_path).is_err());
    assert!(super::tls::HttpTls::load_pem(&big_path, &key_path).is_err());
}

/// A stalled shutdown honors both the idle deadline and `drop_plugin` (TLS `close_notify`
/// loops on pending writes).
#[tokio::test]
async fn shutdown_honors_idle_and_drop_plugin() {
    use std::pin::Pin;
    use std::task::{Context, Poll};

    struct PendingWriter;
    impl tokio::io::AsyncWrite for PendingWriter {
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            _buf: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            Poll::Pending
        }
        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Pending
        }
        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Pending
        }
    }

    let conn = super::HttpConn::new();
    let started = std::time::Instant::now();
    let dropped =
        super::shutdown_stream(&mut PendingWriter, &conn, Duration::from_millis(80)).await;
    assert!(!dropped);
    assert!(started.elapsed() < Duration::from_secs(2));

    let conn = Arc::new(super::HttpConn::new());
    let notifier = Arc::clone(&conn);
    let wake = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(30)).await;
        notifier.out().dropped = true;
        notifier.wake.notify_one();
    });
    let started = std::time::Instant::now();
    let dropped = super::shutdown_stream(&mut PendingWriter, &conn, Duration::from_secs(10)).await;
    wake.await.expect("wake task");
    assert!(dropped);
    assert!(started.elapsed() < Duration::from_secs(2));
}

/// An oversized request head over TLS receives 431 before any handler runs.
#[test]
fn tls_head_too_long_returns_431() {
    let (server_tls, connector) = test_tls_pair();
    let recorder = Arc::new(Recorder {
        take: true,
        ..Recorder::default()
    });
    let plugins = Arc::new(HttpPlugins::default());
    let network = start_with_tls(&recorder, &plugins, None, Some(server_tls), 1024);
    let mut long = b"GET /".to_vec();
    long.resize(super::MAX_HEAD + 100, b'a');
    let rt = runtime();
    let got = rt
        .block_on(async {
            tokio::time::timeout(
                Duration::from_secs(10),
                tls_exchange(network.local_addr(), connector, &long),
            )
            .await
        })
        .expect("timeout");
    assert!(got.starts_with(b"HTTP/1.1 431 "), "{got:?}");
    assert_eq!(recorder.seen().len(), 0);
    network.shutdown();
}

/// A TLS connection takes its place among the taken ones before the handshake: without room it is
/// closed at once.
#[test]
fn a_tls_connection_counts_before_its_handshake() {
    let (server_tls, _connector) = test_tls_pair();
    let recorder = Arc::new(Recorder::default());
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let plugins = Arc::new(HttpPlugins::with_room(0));
    let network = start_with_tls(&recorder, &plugins, Some(tx), Some(server_tls), 1024);
    let started = std::time::Instant::now();
    // Half a `ClientHello`: with room the server would wait for the rest.
    assert_eq!(exchange(&network, &[0x16, 0x03, 0x01]), b"");
    assert!(started.elapsed() < Duration::from_millis(400));
    assert!(rx.try_recv().is_err(), "TLS must not go to NetherNet");
    assert_eq!(recorder.seen().len(), 0);
    network.shutdown();
}

/// Handshakes over the limit of a second have to wait.
#[test]
fn handshakes_are_limited_per_second() {
    let handshakes = super::Handshakes::default();
    let started = std::time::Instant::now();
    let mut allowed = 0;
    while allowed <= super::HANDSHAKES_PER_SECOND && started.elapsed() < Duration::from_secs(10) {
        if handshakes.start() {
            allowed += 1;
        }
    }
    assert_eq!(allowed, super::HANDSHAKES_PER_SECOND + 1);
    assert!(started.elapsed() >= Duration::from_millis(900));
}

/// A certificate set later is what the connections from then on get.
#[test]
fn a_renewed_certificate_is_used_at_once() {
    let (first, _) = test_tls_pair();
    let (second, connector) = test_tls_pair();
    let recorder = Arc::new(Recorder {
        take: true,
        answer: true,
        close: true,
        ..Recorder::default()
    });
    let plugins = Arc::new(HttpPlugins::default());
    let network = start_with_tls(&recorder, &plugins, None, Some(first), 1024);
    network.shared.config.http_tls.set(Some(second));
    let got = runtime().block_on(tls_exchange(network.local_addr(), connector, HEAD));
    assert_eq!(got, ANSWER);
    network.shutdown();
}

/// The tunnel carries Minecraft only: a TLS connection through it is left to Minecraft.
#[test]
fn there_is_no_tls_through_the_tunnel() {
    use tokio_rustls::rustls::pki_types::ServerName;

    let (server_tls, connector) = test_tls_pair();
    let recorder = Arc::new(Recorder {
        take: true,
        ..Recorder::default()
    });
    let plugins = Arc::new(HttpPlugins::default());
    let network = start_with_tls(&recorder, &plugins, None, Some(server_tls), 1024);
    let shaken = runtime().block_on(async {
        let relay = soulshale_platform::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = relay.local_addr().expect("addr");
        let tcp = tokio::net::TcpStream::connect(addr).await.expect("connect");
        let (socket, from) = relay.accept().await.expect("accept");
        network.stream_acceptor().accept_tunnel(socket, from, 1);
        let name = ServerName::try_from("localhost").expect("server name");
        tokio::time::timeout(Duration::from_secs(10), connector.connect(name, tcp)).await
    });
    assert!(shaken.expect("closed in time").is_err());
    assert_eq!(recorder.seen().len(), 0);
    network.shutdown();
}

/// A client that reads slowly gets the end of an answer although nothing is written after it and
/// the connection stays open.
#[tokio::test]
async fn the_end_of_a_tls_answer_does_not_wait_for_another_write() {
    use tokio::io::AsyncReadExt;
    use tokio_rustls::rustls::pki_types::ServerName;

    const LEN: usize = 100_000;
    let (server_tls, connector) = test_tls_pair();
    // Takes less at once than a TLS record.
    let (near, far) = tokio::io::duplex(4096);
    let server = tokio::spawn(async move {
        let stream = server_tls.accept(far).await.expect("handshake");
        let conn = super::HttpConn::new();
        conn.out().queue.push_back(vec![7; LEN]);
        super::run(&conn, stream, b"", Duration::from_secs(20), &|_, _| {}).await
    });
    let name = ServerName::try_from("localhost").expect("server name");
    let mut tls = connector.connect(name, near).await.expect("handshake");
    let mut got = vec![0; LEN];
    tokio::time::timeout(Duration::from_secs(5), tls.read_exact(&mut got))
        .await
        .expect("the end of the answer is missing")
        .expect("read");
    drop(tls);
    assert!(!server.await.expect("server"));
}

/// A lone stalled `0x16` byte closes within the handshake timeout without leaking its Java
/// connection slot, allowing a subsequent TLS request through.
#[test]
fn tls_split_first_byte_and_stalled_handshake() {
    let (server_tls, connector) = test_tls_pair();
    let recorder = Arc::new(Recorder {
        take: true,
        answer: true,
        close: true,
        ..Recorder::default()
    });
    let plugins = Arc::new(HttpPlugins::default());
    let network = start_with_tls(&recorder, &plugins, None, Some(server_tls), 1);

    let started = std::time::Instant::now();
    assert_eq!(exchange(&network, &[0x16]), b"");
    assert!(started.elapsed() < Duration::from_millis(950));
    assert_eq!(recorder.seen().len(), 0);

    let rt = runtime();
    let got = rt
        .block_on(async {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            use tokio_rustls::rustls::pki_types::ServerName;

            tokio::time::timeout(Duration::from_secs(10), async {
                let tcp = tokio::net::TcpStream::connect(network.local_addr())
                    .await
                    .expect("connect");
                let name = ServerName::try_from("localhost").expect("server name");
                let mut tls = connector.connect(name, tcp).await.expect("tls handshake");
                tls.write_all(HEAD).await.expect("send");
                let mut out = Vec::new();
                tls.read_to_end(&mut out).await.expect("clean tls eof");
                out
            })
            .await
        })
        .expect("timeout");
    assert_eq!(got, ANSWER);
    assert_eq!(recorder.tls_flags(), [true, true]);
    network.shutdown();
}
