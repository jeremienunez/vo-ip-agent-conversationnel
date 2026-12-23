# One image for both services; the command selects the program.

# The version of rust-toolchain.toml, which is not copied: rustup would install
# development tools that a build does not need.
FROM rust:1.100.1-slim-bookworm AS build
# `dev` builds much faster, `release` runs much faster.
ARG PROFILE=release
ENV CARGO_PROFILE_DEV_DEBUG=0
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --profile "$PROFILE" --locked --bin voip-signalling --bin voip-api \
    && mkdir /out \
    && case "$PROFILE" in dev) dir=debug ;; *) dir="$PROFILE" ;; esac \
    && cp "target/$dir/voip-signalling" "target/$dir/voip-api" /out/

FROM debian:bookworm-slim
# curl is for the health checks.
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --no-create-home voip
COPY --from=build /out/ /usr/local/bin/
USER voip
CMD ["voip-signalling"]
