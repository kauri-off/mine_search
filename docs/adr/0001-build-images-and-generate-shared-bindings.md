# ADR 0001 Build images and generate shared bindings

Status: Accepted

## Rust container builds

Build the backend and worker from one Dockerfile with separate runtime targets. The planner passes the whole workspace to cargo-chef so its recipe captures each member. The builder uses the prebuilt cargo-chef image and compiles the dependencies before copying the real sources. That keeps application edits from invalidating the dependency layer. Both binaries then build against the same compiled workspace dependencies.

Build both runtime targets sequentially in one Buildx job so the second target can reuse the first target’s local layers. Both builds import the same registry cache. Export that cache from the backend target because it reaches the common build graph. The additional worker runtime stage is cheap to rebuild.

Install libpq development files in the builder and the shared libpq runtime library in the backend image for Diesel’s PostgreSQL linkage. Use the same Debian release for the builder and runtime bases to satisfy the binaries’ glibc requirements. Windows builds bundle libpq without OpenSSL to avoid an OpenSSL source build and its tooling. Those builds require a PostgreSQL connection that works without libpq TLS.

Pin GitHub Actions to immutable commit SHAs. At the time of this record, the pins corresponded to checkout v4.4.0, cache v4.3.0, setup-node v4.4.0, setup-buildx-action v3.12.0, login-action v3.7.0, and build-push-action v6.19.2.

## Protocol bindings

The schemas under `proto/proto` define both services for Rust and TypeScript. `protox` produces descriptors in Rust and passes them to `tonic-prost-build`, removing the build-host dependency on a `protoc` binary. The generated Rust code uses `prost` and `tonic-prost` from `OUT_DIR`. Cargo-machete cannot see those uses, so the crate declares both in its ignore metadata.

From `frontend`, run `npm exec --offline --no -- buf generate` after installing the locked npm dependencies. CI regenerates into a temporary directory and compares both files against `frontend/src/gen`.

## Local artifacts

Ignore Cargo output in `debug/` and `target/`, rustfmt’s `*.rs.bk` backups, and MSVC Windows debug symbols in `*.pdb`.
