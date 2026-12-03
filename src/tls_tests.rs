//! The TLS of the HTTP client that sessions' providers use (arko_ai's, through
//! arko): it offers the hybrid post-quantum key exchange X25519MLKEM768 first.

use std::sync::Arc;

use rustls::crypto::aws_lc_rs::{default_provider, kx_group};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use rustls::sign::CertifiedKey;
use rustls::{HandshakeKind, NamedGroup};

/// A TLS 1.3 server whose only key exchange is X25519MLKEM768, with an
/// Ed25519 key from a fixed seed and a certificate no client trusts.
fn post_quantum_only_server() -> Arc<rustls::ServerConfig> {
    #[derive(Debug)]
    struct Key(Arc<CertifiedKey>);
    impl rustls::server::ResolvesServerCert for Key {
        fn resolve(&self, _: rustls::server::ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
            Some(self.0.clone())
        }
    }

    let provider = rustls::crypto::CryptoProvider {
        kx_groups: vec![kx_group::X25519MLKEM768],
        ..default_provider()
    };
    // PKCS #8 for Ed25519: the algorithm's header, then the 32-byte seed.
    let mut pkcs8 = vec![
        0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04,
        0x20,
    ];
    pkcs8.extend([7; 32]);
    let key = provider
        .key_provider
        .load_private_key(PrivatePkcs8KeyDer::from(pkcs8).into())
        .unwrap();
    let certified = CertifiedKey::new(vec![CertificateDer::from(vec![0x30, 0x00])], key);
    Arc::new(
        rustls::ServerConfig::builder_with_provider(Arc::new(provider))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(Key(Arc::new(certified)))),
    )
}

/// The client lists X25519MLKEM768 first, with a key share for it in its first
/// ClientHello, and X25519 after it. A server that has only X25519MLKEM768
/// then needs no HelloRetryRequest.
#[tokio::test]
async fn provider_requests_offer_x25519mlkem768_first() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut acceptor = rustls::server::Acceptor::default();
        let accepted = loop {
            acceptor.read_tls(&mut socket).unwrap();
            if let Some(accepted) = acceptor.accept().unwrap() {
                break accepted;
            }
        };
        let offered = accepted.client_hello().named_groups().unwrap().to_vec();
        // Takes the ClientHello and answers it (unsent), or fails without a
        // group in common.
        let negotiated = accepted
            .into_connection(post_quantum_only_server())
            .map(|connection| {
                (
                    connection
                        .negotiated_key_exchange_group()
                        .map(|group| group.name()),
                    connection.handshake_kind(),
                )
            })
            .map_err(|(error, _)| error);
        (offered, negotiated)
    });
    // The certificate isn't trusted, so the request fails once the server
    // closes the connection.
    let request = arko_ai::http_client_builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(format!("https://{address}/"))
        .send();
    assert!(request.await.is_err());
    let (offered, negotiated) = server.join().unwrap();
    assert_eq!(
        offered.first(),
        Some(&NamedGroup::X25519MLKEM768),
        "{offered:?}"
    );
    assert!(offered.contains(&NamedGroup::X25519), "{offered:?}");
    assert_eq!(
        negotiated.unwrap(),
        (Some(NamedGroup::X25519MLKEM768), Some(HandshakeKind::Full))
    );
}

/// Cloudflare's trace names the key exchange the client negotiated. It needs
/// the network, so it runs only with `--ignored`.
#[tokio::test]
#[ignore = "reads Cloudflare's trace"]
async fn provider_requests_negotiate_x25519mlkem768_with_a_public_server() {
    let trace = arko_ai::http_client()
        .get("https://cloudflare.com/cdn-cgi/trace")
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(
        trace.lines().any(|line| line == "kex=X25519MLKEM768"),
        "{trace}"
    );
}
