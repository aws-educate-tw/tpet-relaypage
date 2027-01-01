FROM rust:1.101.0-alpine@sha256:8d4d01b8a90fa378730b35ca7a07c6dae02c95a3b4ca5e4905807206f26ae997 AS build
RUN apk add --no-cache build-base ca-certificates cmake perl
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --locked --release --no-default-features --features cloud --bin relaypage \
    && ! readelf -l target/release/relaypage | grep 'Requesting program interpreter'

FROM scratch
COPY --from=build /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY --from=build --chmod=0555 /build/target/release/relaypage /relaypage
USER 10001:10001
ENTRYPOINT ["/relaypage"]
