# The Linux harness (clock-host): the clock's web UI, API, live stream and display model
# on a PC, with simulated hardware. Build context: this directory.
#   docker compose up --build        then open http://localhost:8080
FROM rust:1-slim-bookworm@sha256:e7e97f5b70b6b2ddad4aa07a235d2cf56863618ea254483aebf9e93fbac6f3bc AS build
WORKDIR /src
# rust-toolchain.toml pins the nightly; installing it first keeps it in its own layer.
COPY rust-toolchain.toml ./
RUN cargo --version
COPY . .
# No .git in the build context: pass the commit time for a reproducible build ID.
ARG SOURCE_DATE_EPOCH
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --locked --release -p clock-host \
    && cp target/release/clock-host /usr/local/bin/clock-host

FROM debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /usr/local/bin/clock-host /usr/local/bin/clock-host
RUN useradd --system --home-dir /data --create-home nixie
USER nixie
WORKDIR /data
ENV NIXIE_BIND=0.0.0.0 \
    NIXIE_PORT=8080 \
    NIXIE_CONFIG=/data/nixie-rust.conf
EXPOSE 8080
VOLUME /data
CMD ["clock-host"]
