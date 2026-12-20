# Images of the control plane, with the console inside (ADR-0037), and of the gateway
# node (ADR-0045). From the repository root:
#
#   docker build -f deploy/images/Dockerfile --target control-plane -t lgw/control-plane .
#   docker build -f deploy/images/Dockerfile --target gateway -t lgw/gateway .
#
# Base images are pinned by digest: update them with a pull request, like the CI actions
# and the third-party images in third-party.json. Both images run as a non-root user and
# declare no VOLUME: the installation mounts what it needs.

ARG NODE_IMAGE=docker.io/library/node:22.24.0-slim@sha256:c88745c2d38bc82ba20d2bdfdb18423b1d2b8968dbcfc6dbae140044ed14b31e
ARG RUST_IMAGE=docker.io/library/rust:1.100.1-slim-trixie@sha256:bdf548b9314415469f081d13981d641e7720fb716ca288af2006993cdf8fd819
ARG RUNTIME_IMAGE=gcr.io/distroless/cc-debian13:nonroot@sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd

# --- The console: static files, embedded in the control plane.
FROM ${NODE_IMAGE} AS console
WORKDIR /src/console
COPY console/package.json console/package-lock.json ./
RUN npm ci --no-audit --no-fund
# The build generates the API types from the OpenAPI files.
COPY spec/openapi /src/spec/openapi
COPY console/ ./
RUN npm run build

# --- Both binaries, in one build so that the dependencies compile once.
FROM ${RUST_IMAGE} AS builder
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates crates
COPY spec spec
COPY --from=console /src/console/dist console/dist
# RUSTUP_TOOLCHAIN: the toolchain of the image. The repository's rust-toolchain.toml says
# `stable`, which would make rustup download whatever stable is today.
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/src/target,sharing=locked \
    RUSTUP_TOOLCHAIN="$RUST_VERSION" cargo build --release --locked \
        -p lgw-control-plane --features lgw-control-plane/console \
        -p lgw-gateway \
 && mkdir -p /out/data \
 && cp target/release/control-plane target/release/gateway /out/

# --- Control plane: Admin API, console and distribution to the nodes.
FROM ${RUNTIME_IMAGE} AS control-plane
ARG VERSION=dev
ARG REVISION=unknown
LABEL org.opencontainers.image.title="LLM Enterprise Gateway control plane" \
      org.opencontainers.image.source="https://github.com/MichelePolo/LLMEnterpriseGateway" \
      org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.revision="${REVISION}"
COPY --from=builder /out/control-plane /usr/local/bin/control-plane
USER 65532:65532
EXPOSE 8081
ENTRYPOINT ["/usr/local/bin/control-plane"]

# --- Gateway node. Its state (snapshot copy, event buffer) lives in /var/lib/lgw.
FROM ${RUNTIME_IMAGE} AS gateway
ARG VERSION=dev
ARG REVISION=unknown
LABEL org.opencontainers.image.title="LLM Enterprise Gateway node" \
      org.opencontainers.image.source="https://github.com/MichelePolo/LLMEnterpriseGateway" \
      org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.revision="${REVISION}"
COPY --from=builder /out/gateway /usr/local/bin/gateway
COPY --from=builder --chown=65532:65532 /out/data /var/lib/lgw
ENV GATEWAY_SNAPSHOT_PATH=/var/lib/lgw/snapshot.json
WORKDIR /var/lib/lgw
USER 65532:65532
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/gateway"]

# --- lgw (ADR-0044): one static binary for linux amd64, with musl, so it runs on any
# distribution. The release job passes the references of the images it has just published
# (ADR-0045); without them lgw is a development build, which cannot install.
#
#   docker build -f deploy/images/Dockerfile --target lgw --output type=local,dest=dist \
#     --build-arg LGW_CONTROL_PLANE_IMAGE=... --build-arg LGW_GATEWAY_IMAGE=... .
FROM ${RUST_IMAGE} AS lgw-builder
RUN apt-get update \
 && apt-get install --yes --no-install-recommends musl-tools \
 && rm -rf /var/lib/apt/lists/* \
 && RUSTUP_TOOLCHAIN="$RUST_VERSION" rustup target add x86_64-unknown-linux-musl
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates crates
COPY spec spec
COPY deploy/images/third-party.json deploy/images/third-party.json
COPY deploy/local/bifrost-config.json deploy/local/bifrost-config.json
ARG LGW_CONTROL_PLANE_IMAGE=
ARG LGW_GATEWAY_IMAGE=
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/src/target,sharing=locked \
    RUSTUP_TOOLCHAIN="$RUST_VERSION" cargo build --release --locked \
        --target x86_64-unknown-linux-musl -p lgw-cli \
 && mkdir -p /out \
 && cp target/x86_64-unknown-linux-musl/release/lgw /out/

FROM scratch AS lgw
COPY --from=lgw-builder /out/lgw /lgw
