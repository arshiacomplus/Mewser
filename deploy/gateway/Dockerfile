FROM rust:1-slim-bookworm AS builder

WORKDIR /src

RUN apt-get update \
    && apt-get install -y --no-install-recommends gcc libc6-dev \
    && rm -rf /var/lib/apt/lists/*

COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY web-ui ./web-ui

RUN cargo build --release --locked -p mewser-gateway

FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --no-create-home --uid 10001 mewser

COPY --from=builder /src/target/release/mewser-gateway /usr/local/bin/mewser-gateway

USER mewser
EXPOSE 4040

ENTRYPOINT ["/usr/local/bin/mewser-gateway"]
