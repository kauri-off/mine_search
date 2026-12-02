use std::{fs, net::Ipv4Addr, sync::Arc, time::Duration};

use proto::api::{Empty, api_client::ApiClient, api_server::ApiServer};
use tokio::net::TcpListener;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::{
    Code, Request,
    transport::{Certificate, ClientTlsConfig, Endpoint},
};

use crate::{
    auth, config::BackendConfig, database::DatabaseWrapper, registry::WorkerRegistry,
    server_builder, services::api::ApiService, state::AppState,
};

#[test]
fn incomplete_tls_config_names_the_missing_setting() {
    for (setting, missing) in [("tls_cert", "tls_key"), ("tls_key", "tls_cert")] {
        let config: BackendConfig =
            toml::from_str(&format!("password = 'synthetic'\n{setting} = 'unused.pem'")).unwrap();
        let error = server_builder(&config).err().unwrap();
        assert_eq!(
            error.to_string(),
            format!("[backend].{missing} is required when [backend].{setting} is set")
        );
    }
}

async fn connect(
    config: &BackendConfig,
    trusted_certificate: Option<String>,
) -> (
    ApiClient<tonic::transport::Channel>,
    tokio::task::JoinHandle<Result<(), tonic::transport::Error>>,
) {
    let db = Arc::new(DatabaseWrapper::establish(
        "postgresql://synthetic@127.0.0.1/synthetic",
    ));
    let api = ApiServer::new(ApiService {
        state: Arc::new(AppState {
            registry: Arc::new(WorkerRegistry::new(db.clone())),
            db,
            events: Default::default(),
        }),
    });
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let scheme = if trusted_certificate.is_some() {
        "https"
    } else {
        "http"
    };
    let mut endpoint = Endpoint::from_shared(format!("{scheme}://{addr}"))
        .unwrap()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(5));
    if let Some(cert) = trusted_certificate {
        endpoint = endpoint
            .tls_config(
                ClientTlsConfig::new()
                    .domain_name("localhost")
                    .ca_certificate(Certificate::from_pem(cert)),
            )
            .unwrap();
    }
    let server = tokio::spawn(
        server_builder(config)
            .unwrap()
            .add_service(api)
            .serve_with_incoming(TcpListenerStream::new(listener)),
    );
    (ApiClient::new(endpoint.connect().await.unwrap()), server)
}

fn session_request() -> Request<Empty> {
    let now = chrono::Utc::now().timestamp() as usize;
    let token = auth::jwt_encode(&auth::Claims {
        exp: now + 60,
        iat: now,
    })
    .unwrap();
    let mut request = Request::new(Empty {});
    request
        .metadata_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    request
}

#[tokio::test]
async fn absent_tls_pair_accepts_plaintext_for_a_proxy() {
    let config = toml::from_str("password = 'synthetic'").unwrap();
    let (mut client, server) = connect(&config, None).await;
    client.me(session_request()).await.unwrap();
    server.abort();
}

#[tokio::test]
async fn valid_tls_pair_accepts_a_verified_tls_connection() {
    let temp = tempfile::tempdir().unwrap();
    let cert_path = temp.path().join("cert.pem");
    let key_path = temp.path().join("key.pem");
    let rcgen::CertifiedKey { cert, signing_key } =
        rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
    let cert_pem = cert.pem();
    fs::write(&cert_path, &cert_pem).unwrap();
    fs::write(&key_path, signing_key.serialize_pem()).unwrap();

    let mut config: BackendConfig = toml::from_str("password = 'synthetic'").unwrap();
    config.tls_cert = Some(cert_path.to_str().unwrap().into());
    config.tls_key = Some(key_path.to_str().unwrap().into());
    let (mut client, server) = connect(&config, Some(cert_pem)).await;
    client.me(session_request()).await.unwrap();
    server.abort();
}

#[tokio::test]
#[allow(deprecated)]
async fn legacy_stack_update_route_requires_a_session_and_is_retired() {
    let config = toml::from_str("password = 'synthetic'").unwrap();
    let (mut client, server) = connect(&config, None).await;
    let unauthenticated = client.trigger_update(Empty {}).await.unwrap_err();
    assert_eq!(unauthenticated.code(), Code::Unauthenticated);
    let retired = client.trigger_update(session_request()).await.unwrap_err();
    assert_eq!(retired.code(), Code::Unimplemented);
    assert!(retired.message().contains("Docker Compose"));
    server.abort();
}
