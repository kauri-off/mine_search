use std::{net::Ipv4Addr, sync::Arc, time::Duration};

use diesel::connection::SimpleConnection;
use proto::api::{
    ExportServersRequest, JoinStatus, ServerListRequest, ServerListResponse, ServerSort,
    api_client::ApiClient, api_server::ApiServer,
};
use tokio::net::TcpListener;
use tokio_stream::wrappers::TcpListenerStream;
use tonic::{Request, transport::Server};

use super::ApiService;
use crate::{
    auth, database::DatabaseWrapper, registry::WorkerRegistry, state::AppState,
    test_database::TestDatabase,
};

fn request<T>(body: T) -> Request<T> {
    let now = chrono::Utc::now().timestamp() as usize;
    let token = auth::jwt_encode(&auth::Claims {
        exp: now + 300,
        iat: now,
    })
    .unwrap();
    let mut request = Request::new(body);
    request.set_timeout(Duration::from_secs(10));
    request
        .metadata_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    request
}

fn ids(page: &ServerListResponse) -> Vec<i32> {
    page.servers.iter().map(|server| server.id).collect()
}

async fn exported_ids(
    api: &mut ApiClient<tonic::transport::Channel>,
    filters: Option<ServerListRequest>,
    max_rows: Option<i64>,
) -> Vec<i32> {
    let mut stream = api
        .export_servers(request(ExportServersRequest { filters, max_rows }))
        .await
        .unwrap()
        .into_inner();
    let header = stream.message().await.unwrap().unwrap().csv;
    assert!(header.starts_with("id,ip,port,") && header.lines().count() == 1);
    let mut csv = String::new();
    while let Some(chunk) = stream.message().await.unwrap() {
        csv.push_str(&chunk.csv);
    }
    csv.lines()
        .map(|row| row.split_once(',').unwrap().0.parse().unwrap())
        .collect()
}

#[tokio::test]
async fn runtime_catalog_list_and_export_agree_on_selection() {
    let database = TestDatabase::create();
    let mut seed = database.connect();
    seed.batch_execute(
        "WITH fixture(id, players_online, ping, updated, checked, status, version, motd) AS (VALUES
             ( 1,  0,     NULL, 3, FALSE, 'undetermined', 'Paper',   '100%_real'),
             ( 2,  7,        8, 2, FALSE, 'undetermined', 'Paper',   '100%_real'),
             ( 3,  7,        8, 1, FALSE, 'undetermined', 'Paper',   '100%_real'),
             ( 4, 30,        2, 2, FALSE, 'undetermined', 'Paper',   '100%_real'),
             ( 5,  7,     NULL, 1, FALSE, 'undetermined', 'Paper',   '100%_real'),
             ( 6, 32767,  NULL, 2, FALSE, 'undetermined', 'Paper',   '100%_real'),
             ( 7,  7,        8, 2, TRUE,  'undetermined', 'Paper',   '100%_real'),
             ( 8,  7,        8, 2, FALSE, 'undetermined', 'Paper',   '100%_real'),
             ( 9,  7,        8, 2, FALSE, 'whitelist',    'Paper',   '100%_real'),
             (10,  7,        8, 2, FALSE, 'undetermined', 'Paper',   '100XYreal'),
             (11,  7,        8, 2, FALSE, 'undetermined', 'Vanilla', '100%_real')
         )
         INSERT INTO servers (id, ip, port, version_name, protocol, description, is_online_mode,
                              is_checked, players_online, players_max, ping, created_at, updated_at,
                              requires_mods, join_status, motd)
         SELECT id, '192.0.2.' || id, 25565, version, 767, json_object('text', motd), TRUE,
                checked, players_online, 32767, ping, 1767225600000000, 1767225600000000 + updated,
                FALSE, status, motd
         FROM fixture;
         INSERT INTO players (server_id, name, status, last_seen_at)
         VALUES (3, 'regular', 'regular', 1767225600000000),
                (5, 'admin', 'admin', 1767225600000000),
                (8, 'unknown', 'none', 1767225600000000);",
    )
    .unwrap();
    drop(seed);

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let db = Arc::new(DatabaseWrapper::establish(database.path()));
    let service = ApiServer::new(ApiService {
        state: Arc::new(AppState {
            registry: Arc::new(WorkerRegistry::new(db.clone())),
            db,
            events: Default::default(),
            advanced: Default::default(),
        }),
    });
    let server = tokio::spawn(
        Server::builder()
            .add_service(service)
            .serve_with_incoming(TcpListenerStream::new(listener)),
    );
    let mut api = ApiClient::connect(endpoint).await.unwrap();

    let selected = ServerListRequest {
        checked: Some(false),
        has_none_players: Some(false),
        join_status: Some(JoinStatus::Undetermined as i32),
        query: Some("  %_  ".into()),
        version: Some(" pApEr ".into()),
        min_players: Some(0),
        ..Default::default()
    };
    let newest = [6, 5, 4, 3, 2, 1];
    let exported = exported_ids(
        &mut api,
        Some(ServerListRequest {
            limit: 1,
            offset_id: Some(1),
            sort: Some(ServerSort::PingAsc as i32),
            cursor: Some("ignored by export".into()),
            ..selected.clone()
        }),
        None,
    )
    .await;
    assert_eq!(exported, newest);

    for (sort, order) in [
        (None, newest),
        (Some(ServerSort::PlayersDesc), [6, 4, 5, 3, 2, 1]),
        (Some(ServerSort::PingAsc), [4, 3, 2, 6, 5, 1]),
        (Some(ServerSort::RecentlyUpdated), [1, 6, 4, 2, 5, 3]),
    ] {
        let mut query = ServerListRequest {
            limit: 2,
            sort: sort.map(|sort| sort as i32),
            ..selected.clone()
        };
        let mut listed = Vec::new();
        for expected in order.chunks(2) {
            if !listed.is_empty() {
                assert!(query.cursor.is_some(), "missing continuation for {sort:?}");
            }
            let page = api
                .list_servers(request(query.clone()))
                .await
                .unwrap()
                .into_inner();
            let page_ids = ids(&page);
            assert_eq!(page_ids, expected, "page for {sort:?}");
            listed.extend(page_ids);
            query.cursor = page.next_cursor;
        }
        if query.cursor.is_some() {
            let terminal = api.list_servers(request(query)).await.unwrap().into_inner();
            assert!(terminal.servers.is_empty() && terminal.next_cursor.is_none());
        }
        if sort.is_some() {
            listed.sort_unstable_by(|a, b| b.cmp(a));
        }
        assert_eq!(listed, exported, "CSV membership for {sort:?}");
    }

    let reset = ServerListRequest::default();
    let all: Vec<_> = (1..=11).rev().collect();
    for (filters, expected) in [
        (&reset, all.as_slice()),
        (
            &ServerListRequest {
                checked: Some(true),
                ..selected.clone()
            },
            &[7][..],
        ),
        (
            &ServerListRequest {
                has_none_players: Some(true),
                ..selected.clone()
            },
            &[8][..],
        ),
        (
            &ServerListRequest {
                join_status: None,
                ..selected.clone()
            },
            &[9, 6, 5, 4, 3, 2, 1][..],
        ),
        (
            &ServerListRequest {
                max_ping: Some(8),
                ..selected.clone()
            },
            &[4, 3, 2][..],
        ),
        (
            &ServerListRequest {
                min_players: Some(32767),
                ..selected.clone()
            },
            &[6][..],
        ),
        (
            &ServerListRequest {
                min_players: Some(32768),
                ..selected.clone()
            },
            &[][..],
        ),
    ] {
        let page = api
            .list_servers(request(filters.clone()))
            .await
            .unwrap()
            .into_inner();
        let csv = exported_ids(&mut api, Some(filters.clone()), None).await;
        assert_eq!(
            (ids(&page).as_slice(), csv.as_slice()),
            (expected, expected),
            "{filters:?}"
        );
        assert!(page.next_cursor.is_none());
    }
    database
        .connect()
        .batch_execute(r#"UPDATE servers SET motd = 'СЕРВЕР "Мир"' WHERE id = 7;"#)
        .unwrap();
    for term in ["сервер", "рв", r#""мир""#] {
        let filter = ServerListRequest {
            query: Some(term.into()),
            ..Default::default()
        };
        let page = api
            .list_servers(request(filter.clone()))
            .await
            .unwrap()
            .into_inner();
        assert_eq!(ids(&page), [7], "lookup for {term}");
        assert_eq!(exported_ids(&mut api, Some(filter), None).await, [7]);
    }
    let old_text = api
        .list_servers(request(ServerListRequest {
            query: Some("100%_real".into()),
            ..Default::default()
        }))
        .await
        .unwrap()
        .into_inner();
    assert!(
        !ids(&old_text).contains(&7),
        "updating MOTD removes the old FTS entry"
    );

    assert_eq!(exported_ids(&mut api, None, None).await, all);
    assert_eq!(
        exported_ids(&mut api, Some(selected), Some(2)).await,
        newest[..2]
    );

    server.abort();
    assert!(server.await.unwrap_err().is_cancelled());
}
