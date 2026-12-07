FROM rust:1.96-bookworm AS build
WORKDIR /src
COPY alpha-composio/ alpha-composio/
COPY alpha-server/ alpha-server/
# A single job fits the initial hosted instance alongside its other services.
RUN cargo build --locked --release --jobs 1 --manifest-path alpha-server/Cargo.toml

FROM debian:bookworm-slim
COPY --from=build /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY --from=build /src/alpha-server/target/release/sydekyks-alpha /usr/local/bin/sydekyks
COPY frontend/ /srv/frontend/
USER 10001:10001
ENTRYPOINT ["/usr/local/bin/sydekyks"]
