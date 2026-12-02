# See docs/adr/0001-build-images-and-generate-shared-bindings.md#rust-container-builds
FROM lukemathwalker/cargo-chef:latest-rust-1.93.1-trixie@sha256:a5dba3bcdb078c5e7697bbbc89d0ff8f6685c9720f7248299849249baea94673 AS chef
WORKDIR /app

FROM chef AS planner
COPY Cargo.toml Cargo.lock ./
COPY worker/Cargo.toml worker/
COPY worker/src worker/src
COPY backend/Cargo.toml backend/
COPY backend/src backend/src
COPY proto/Cargo.toml proto/build.rs proto/
COPY proto/src proto/src
COPY proto/proto proto/proto
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS builder
# See docs/adr/0001-build-images-and-generate-shared-bindings.md#rust-container-builds
RUN apt-get update \
    && apt-get install -y --no-install-recommends libpq-dev libssl-dev pkg-config \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY --from=planner /app/recipe.json recipe.json
RUN cargo chef cook --release --locked --recipe-path recipe.json

COPY Cargo.toml Cargo.lock ./
COPY worker/Cargo.toml worker/
COPY worker/src worker/src
COPY backend/Cargo.toml backend/
COPY backend/src backend/src
COPY backend/migrations backend/migrations
COPY proto/Cargo.toml proto/build.rs proto/
COPY proto/src proto/src
COPY proto/proto proto/proto

RUN cargo build --release --locked -p worker -p backend

# See docs/adr/0001-build-images-and-generate-shared-bindings.md#rust-container-builds
FROM debian:trixie-slim@sha256:a72b4433de1cf7d6bae0c4cee74d0547f58601a643b3375f070c51600d63b6b2 AS worker
WORKDIR /app

COPY --from=builder /app/target/release/worker .
RUN mkdir -p /app/data && chmod 1777 /app/data

CMD ["./worker"]

FROM debian:trixie-slim@sha256:a72b4433de1cf7d6bae0c4cee74d0547f58601a643b3375f070c51600d63b6b2 AS backend
WORKDIR /app
RUN apt-get update \
    && apt-get install -y --no-install-recommends libpq5 \
    && rm -rf /var/lib/apt/lists/*

COPY --from=builder /app/target/release/backend .

EXPOSE 3000

CMD ["./backend"]
