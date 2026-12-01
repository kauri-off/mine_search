use diesel::{OptionalExtension, prelude::*, upsert::excluded};
use diesel_async::RunQueryDsl;
use prost::Message;
use proto::worker::{SetName, WorkerConfig};
use tonic::Status;

use super::Edit;
use crate::{database::DatabaseWrapper, schema::worker_desired_settings::dsl as settings};

#[derive(Default)]
pub(super) struct DesiredSettings {
    pub name: Option<SetName>,
    pub config: Option<WorkerConfig>,
}

fn storage_error(error: impl std::fmt::Display) -> Status {
    tracing::error!("worker desired settings: {error}");
    Status::internal("database error")
}

pub(super) async fn load(db: &DatabaseWrapper, id: &str) -> Result<DesiredSettings, Status> {
    let mut conn = db.conn().await.map_err(storage_error)?;
    let row = settings::worker_desired_settings
        .find(id.as_bytes())
        .select((settings::desired_name, settings::desired_config))
        .first::<(Option<Vec<u8>>, Option<Vec<u8>>)>(&mut conn)
        .await
        .optional()
        .map_err(storage_error)?;
    let (name, config) = row.unwrap_or_default();
    Ok(DesiredSettings {
        // SQL NULL means no override. An empty SetName message explicitly clears the name.
        name: name
            .as_deref()
            .map(SetName::decode)
            .transpose()
            .map_err(storage_error)?,
        config: config
            .as_deref()
            .map(WorkerConfig::decode)
            .transpose()
            .map_err(storage_error)?,
    })
}

impl Edit {
    pub(super) async fn persist(&self, db: &DatabaseWrapper, id: &str) -> Result<(), Status> {
        let mut conn = db.conn().await.map_err(storage_error)?;
        match self {
            Self::Name(name) => {
                diesel::insert_into(settings::worker_desired_settings)
                    .values((
                        settings::worker_id.eq(id.as_bytes()),
                        settings::desired_name.eq(name.encode_to_vec()),
                    ))
                    .on_conflict(settings::worker_id)
                    .do_update()
                    .set(settings::desired_name.eq(excluded(settings::desired_name)))
                    .execute(&mut conn)
                    .await
            }
            Self::Config(config) => {
                diesel::insert_into(settings::worker_desired_settings)
                    .values((
                        settings::worker_id.eq(id.as_bytes()),
                        settings::desired_config.eq(config.encode_to_vec()),
                    ))
                    .on_conflict(settings::worker_id)
                    .do_update()
                    .set(settings::desired_config.eq(excluded(settings::desired_config)))
                    .execute(&mut conn)
                    .await
            }
        }
        .map_err(storage_error)?;
        Ok(())
    }
}
