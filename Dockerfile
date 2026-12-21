# kunai-server and the kunai CLI. The browser assets (WASM, editor bundle)
# are committed under crates/kunai-server/static and compiled into the
# server, so this build needs neither Node nor the wasm32 target.
#   docker build -t kunai .
FROM rust:1.97-slim-bookworm AS build
WORKDIR /src
COPY . .
# Optional: an extra CA certificate for builds behind a TLS-intercepting
# proxy (docker build --secret id=extra_ca,src=/path/ca.pem). Unused otherwise.
RUN --mount=type=secret,id=extra_ca \
    --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    if [ -s /run/secrets/extra_ca ]; then \
      export CARGO_HTTP_CAINFO=/run/secrets/extra_ca SSL_CERT_FILE=/run/secrets/extra_ca; fi; \
    cargo build --locked --release -p kunai-server -p kunai-cli \
 && install -D target/release/kunai-server target/release/kunai -t /out

FROM debian:bookworm-slim
# No packages needed: CA roots (for R2 and Cloudflare purges) come from the
# build image, and the health check is a kunai-server subcommand.
COPY --from=build /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
RUN useradd --system --uid 10001 --home-dir /data kunai && mkdir /data && chown kunai /data
COPY --from=build /out/ /usr/local/bin/
USER kunai
ENV KUNAI_DATA=/data KUNAI_BIND=0.0.0.0:8080 RUST_LOG=info
VOLUME /data
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s CMD ["kunai-server", "healthcheck"]
ENTRYPOINT ["kunai-server"]
CMD ["serve"]
