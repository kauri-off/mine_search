// See docs/adr/0001-build-images-and-generate-shared-bindings.md#protocol-bindings
pub mod api {
    tonic::include_proto!("api");
}

pub mod worker {
    tonic::include_proto!("worker");
}
