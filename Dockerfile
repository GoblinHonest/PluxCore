# PluxCore server host — small static binary, plugins hot-installed at runtime.
FROM rust:1-slim AS build
WORKDIR /src
COPY crates ./crates
RUN cargo build --release --manifest-path crates/Cargo.toml -p pluxcore-host-server

FROM debian:bookworm-slim
COPY --from=build /src/crates/target/release/pluxcore-host-server /usr/local/bin/
ENV PLUXCORE_ADDR=0.0.0.0:7788 PLUXCORE_PLUGIN_DIR=/plugins
VOLUME /plugins
EXPOSE 7788
ENTRYPOINT ["pluxcore-host-server"]
