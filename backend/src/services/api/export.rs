use std::sync::Arc;

use chrono::{DateTime, Utc};
use diesel::prelude::*;
use diesel_async::RunQueryDsl;
use futures::{Stream, stream};
use proto::api::{ExportChunk, ExportServersRequest};
use tonic::Status;

use super::{
    conn,
    convert::{filters_from, page_limit},
    db_err,
};
use crate::{
    database::DatabaseWrapper, models::servers::JoinStatus, schema::servers,
    server_filters::ServerFilters,
};

const BATCH: i64 = 1000;
const MAX_ROWS: i64 = 100_000;
const HEADER: &str = "id,ip,port,version,protocol,motd,licensed,online,players_online,players_max,ping_ms,join_status,updated_at\n";

#[derive(Queryable, Selectable)]
#[diesel(table_name = servers)]
#[diesel(check_for_backend(diesel::pg::Pg))]
struct ExportRow {
    id: i32,
    ip: String,
    port: i32,
    version_name: String,
    protocol: i32,
    motd: String,
    is_online_mode: bool,
    is_online: bool,
    players_online: i16,
    players_max: i16,
    ping: Option<i64>,
    join_status: JoinStatus,
    updated_at: DateTime<Utc>,
}

// MOTD and version are attacker-controlled, so spreadsheet formula prefixes are neutralised.
fn csv_text(value: &str) -> String {
    let guarded = if value.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{value}")
    } else {
        value.to_string()
    };
    if guarded.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", guarded.replace('"', "\"\""))
    } else {
        guarded
    }
}

fn join_status_label(status: JoinStatus) -> &'static str {
    match status {
        JoinStatus::Undetermined => "undetermined",
        JoinStatus::Spoofable => "spoofable",
        JoinStatus::Whitelist => "whitelist",
        JoinStatus::Password => "password",
        JoinStatus::Modded => "modded",
        JoinStatus::Broken => "broken",
    }
}

fn csv_row(row: &ExportRow) -> String {
    format!(
        "{},{},{},{},{},{},{},{},{},{},{},{},{}\n",
        row.id,
        csv_text(&row.ip),
        row.port,
        csv_text(&row.version_name),
        row.protocol,
        csv_text(&row.motd),
        row.is_online_mode,
        row.is_online,
        row.players_online,
        row.players_max,
        row.ping.map(|p| p.to_string()).unwrap_or_default(),
        join_status_label(row.join_status),
        row.updated_at.to_rfc3339(),
    )
}

async fn load_batch(
    db: &DatabaseWrapper,
    filters: &ServerFilters,
    before_id: Option<i32>,
    limit: i64,
) -> Result<Vec<ExportRow>, Status> {
    let mut conn = conn(db).await?;
    let mut query = crate::apply_server_filters!(servers::table, filters)
        .select(ExportRow::as_select())
        .order(servers::id.desc())
        .limit(limit)
        .into_boxed();
    if let Some(id) = before_id {
        query = query.filter(servers::id.lt(id));
    }
    query
        .load(&mut conn)
        .await
        .map_err(|e| db_err("export servers", e))
}

struct ExportState {
    db: Arc<DatabaseWrapper>,
    filters: ServerFilters,
    before_id: Option<i32>,
    remaining: i64,
    header_pending: bool,
}

pub fn stream(
    db: Arc<DatabaseWrapper>,
    body: ExportServersRequest,
) -> Result<impl Stream<Item = Result<ExportChunk, Status>> + Send + 'static, Status> {
    let filters = filters_from(&body.filters.unwrap_or_default())?;
    let state = ExportState {
        db,
        filters,
        before_id: None,
        remaining: page_limit(body.max_rows.unwrap_or(MAX_ROWS), MAX_ROWS, MAX_ROWS),
        header_pending: true,
    };

    Ok(stream::try_unfold(state, |mut st| async move {
        if st.header_pending {
            st.header_pending = false;
            return Ok(Some((
                ExportChunk {
                    csv: HEADER.to_string(),
                },
                st,
            )));
        }
        if st.remaining <= 0 {
            return Ok(None);
        }
        let batch = BATCH.min(st.remaining);
        let rows = load_batch(&st.db, &st.filters, st.before_id, batch).await?;
        let Some(last) = rows.last() else {
            return Ok(None);
        };
        st.before_id = Some(last.id);
        st.remaining = if (rows.len() as i64) < batch {
            0
        } else {
            st.remaining - rows.len() as i64
        };
        let csv = rows.iter().map(csv_row).collect();
        Ok(Some((ExportChunk { csv }, st)))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_quotes_structure_and_blocks_formulas() {
        assert_eq!(csv_text("plain"), "plain");
        assert_eq!(csv_text("a,b"), "\"a,b\"");
        assert_eq!(csv_text("say \"hi\"\nnow"), "\"say \"\"hi\"\"\nnow\"");
        assert_eq!(csv_text("=HYPERLINK(1)"), "'=HYPERLINK(1)");
        assert_eq!(csv_text("@cmd,x"), "\"'@cmd,x\"");
    }
}
