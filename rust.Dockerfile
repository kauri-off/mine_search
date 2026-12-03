FROM lukemathwalker/cargo-chef:0.1.78-rust-1.100.1-trixie@sha256:ce8f4df3c7cf9175bb96447497a6a9548554b7e4368cfaac3cee490f3d37a893 AS chef
WORKDIR /app

FROM chef AS planner
COPY Cargo.toml Cargo.lock ./
COPY worker/Cargo.toml worker/
COPY worker/src worker/src
COPY backend/Cargo.toml backend/build.rs backend/
COPY backend/src backend/src
COPY proto/Cargo.toml proto/build.rs proto/
COPY proto/src proto/src
COPY proto/proto proto/proto
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS builder
RUN apt-get update \
    && apt-get install -y --no-install-recommends libssl-dev pkg-config \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY --from=planner /app/recipe.json recipe.json
RUN cargo chef cook --release --locked --recipe-path recipe.json

COPY Cargo.toml Cargo.lock ./
COPY worker/Cargo.toml worker/
COPY worker/src worker/src
COPY backend/Cargo.toml backend/build.rs backend/
COPY backend/src backend/src
COPY backend/migrations backend/migrations
COPY proto/Cargo.toml proto/build.rs proto/
COPY proto/src proto/src
COPY proto/proto proto/proto

RUN cargo build --release --locked -p worker -p backend

FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0 AS worker
WORKDIR /app

COPY --from=builder /app/target/release/worker .
RUN mkdir -p /app/data && chmod 1777 /app/data

CMD ["./worker"]

FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0 AS backend
WORKDIR /app
COPY --from=builder /app/target/release/backend .

EXPOSE 3000

CMD ["./backend"]
