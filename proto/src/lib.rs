pub mod api {
    tonic::include_proto!("api");
}

pub mod worker {
    tonic::include_proto!("worker");

    pub const ADVANCED_PROBE_VERSION: u32 = 4;
}
