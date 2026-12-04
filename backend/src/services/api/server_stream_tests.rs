use std::{net::Ipv4Addr, pin::pin, sync::Arc, time::Duration};

use diesel::prelude::*;
use diesel_async::RunQueryDsl;
use futures::{StreamExt, poll};
use proto::{
    api::{
        OverwriteServerRequest, ServerDeleteRequest, ServerInfoRequest, UpdateServerRequest,
        api_client::ApiClient, api_server::ApiServer,
    },
    worker::ServerReport,
};
use tokio::{net::TcpListener, time::timeout};
use tokio_stream::wrappers::TcpListenerStream;
use tonic::{Code, Request, transport::Server};

use super::{ApiService, servers};
use crate::{
    auth, database::DatabaseWrapper, persistence, schema::servers as server_rows, state::AppState,
    test_database::TestDatabase,
};

const IP: &str = "192.0.2.42";
const DEADLINE: Duration = Duration::from_secs(5);

fn setup() -> (TestDatabase, Arc<AppState>) {
    let database = TestDatabase::create();
    let db = Arc::new(DatabaseWrapper::establish(database.path()));
    let state = Arc::new(AppState {
        registry: Arc::new(crate::registry::WorkerRegistry::new(db.clone())),
        db,
        events: Default::default(),
    });
    (database, state)
}

async fn discover(state: &AppState, port: i32, result_id: &str) -> i32 {
    persistence::persist_discovered(
        &state.db,
        ServerReport {
            ip: IP.into(),
            port,
            version_name: "Synthetic fixture".into(),
            description_json: r#"{"text":"Synthetic report"}"#.into(),
            ..Default::default()
        },
        result_id,
    )
    .await
    .unwrap()
    .unwrap()
}

#[tokio::test]
async fn runtime_detail_stream_ends_on_delete_even_if_address_is_recreated() {
    let (_database, state) = setup();
    let original = discover(&state, 25565, "detail-original").await;
    let sibling = discover(&state, 25566, "detail-sibling").await;
    assert_ne!(original, sibling);
    let mut local = pin!(servers::stream_info(state.clone(), original).await.unwrap());
    assert_eq!(local.next().await.unwrap().unwrap().id, original);

    timeout(DEADLINE, async {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let service = ApiServer::new(ApiService {
            state: state.clone(),
        });
        let server = tokio::spawn(
            Server::builder()
                .add_service(service)
                .serve_with_incoming(TcpListenerStream::new(listener)),
        );
        let now = chrono::Utc::now().timestamp() as usize;
        let token = auth::jwt_encode(&auth::Claims {
            exp: now + 300,
            iat: now,
        })
        .unwrap();
        let authorization = format!("Bearer {token}");
        let channel = tonic::transport::Endpoint::from_shared(endpoint)
            .unwrap()
            .connect()
            .await
            .unwrap();
        let mut api = ApiClient::with_interceptor(channel, move |mut request: Request<()>| {
            request
                .metadata_mut()
                .insert("authorization", authorization.parse().unwrap());
            Ok(request)
        });
        let request = ServerInfoRequest {
            server_id: original,
        };
        let mut remote = api.stream_server_info(request).await.unwrap().into_inner();
        assert_eq!(remote.message().await.unwrap().unwrap().id, original);
        api.update_server(UpdateServerRequest {
            server_id: original,
            is_checked: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();
        assert!(remote.message().await.unwrap().unwrap().is_checked);
        assert!(local.next().await.unwrap().unwrap().is_checked);
        let conflict = api
            .overwrite_server(OverwriteServerRequest {
                server_id: original,
                port: Some(25566),
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert_eq!(conflict.code(), Code::AlreadyExists);

        api.delete_server(ServerDeleteRequest { id: original })
            .await
            .unwrap();

        let missing = remote.message().await.unwrap_err();
        assert_eq!(missing.code(), Code::NotFound);
        assert_eq!(missing.message(), format!("server '{original}' not found"));
        assert!(remote.message().await.unwrap().is_none());
        assert_eq!(
            api.stream_server_info(request).await.unwrap_err().code(),
            Code::NotFound
        );

        let replacement = discover(&state, 25565, "detail-replacement").await;
        assert_ne!(replacement, original);
        state.events.notify(replacement);
        assert_eq!(
            local.next().await.unwrap().unwrap_err().code(),
            Code::NotFound
        );
        assert!(local.next().await.is_none());

        let intact = api
            .get_server_info(ServerInfoRequest { server_id: sibling })
            .await
            .unwrap()
            .into_inner();
        assert_eq!(
            (intact.id, intact.ip.as_str(), intact.port),
            (sibling, IP, 25566)
        );
        assert!(!intact.is_checked);
        let mut fresh = api
            .stream_server_info(ServerInfoRequest {
                server_id: replacement,
            })
            .await
            .unwrap()
            .into_inner();
        assert_eq!(fresh.message().await.unwrap().unwrap().id, replacement);
        server.abort();
    })
    .await
    .expect("detail stream did not complete the delete/recreate checks");
}

#[tokio::test]
async fn runtime_detail_stream_subscribes_before_loading_its_initial_snapshot() {
    let (_database, state) = setup();
    let id = discover(&state, 25565, "detail-subscribe").await;
    let pool_size = state.db.pool.status().max_size;
    let mut connections = Vec::with_capacity(pool_size);
    for _ in 0..pool_size {
        connections.push(state.db.conn().await.unwrap());
    }
    let mut open = pin!(servers::stream_info(state.clone(), id));
    assert!(poll!(open.as_mut()).is_pending());

    diesel::update(server_rows::table.find(id))
        .set(server_rows::version_name.eq("Changed during initial load"))
        .execute(&mut connections[0])
        .await
        .unwrap();
    state.events.notify(id);
    drop(connections);

    let mut stream = pin!(open.await.unwrap());
    let initial = stream.next().await.unwrap().unwrap();
    assert_eq!(initial.id, id);
    assert_eq!(initial.version_name, "Changed during initial load");
    let queued = timeout(DEADLINE, stream.next())
        .await
        .expect("detail stream missed the event queued during initial load")
        .unwrap()
        .unwrap();
    assert_eq!(queued, initial);
}
