# ---------- web ----------
FROM node:22-alpine AS web

WORKDIR /web

COPY client/package.json client/package-lock.json ./
RUN npm ci

COPY client/ ./
RUN npm run build

# ---------- builder ----------
FROM rust:1-slim AS builder

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates musl-dev musl-tools pkg-config \
    && rm -rf /var/lib/apt/lists/* \
    && rustup target add x86_64-unknown-linux-musl

ENV CC_x86_64_unknown_linux_musl=musl-gcc \
    CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=musl-gcc

WORKDIR /src

COPY Cargo.toml ./
COPY server ./server
COPY crates ./crates

RUN cargo build --release --target x86_64-unknown-linux-musl -p mm-server

# ---------- runtime ----------
FROM alpine:3.20

RUN apk add --no-cache ca-certificates ffmpeg \
    && addgroup -g 10001 mm \
    && adduser -D -u 10001 -G mm -h /data mm \
    && mkdir -p /data \
    && chown 10001:10001 /data

COPY --from=builder /src/target/x86_64-unknown-linux-musl/release/mm-server /usr/local/bin/mm-server
COPY --from=web /web/dist /app/static

ENV MM_STATIC_DIR=/app/static

WORKDIR /data
USER 10001:10001

EXPOSE 8080

ENTRYPOINT ["mm-server"]
