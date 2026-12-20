# Build with the repository root as the context.
FROM node:24-bookworm-slim AS admin
WORKDIR /admin
COPY server/admin/package.json server/admin/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY server/admin/index.html server/admin/tsconfig.json server/admin/vite.config.ts ./
COPY server/admin/public/ public/
COPY server/admin/src/ src/
RUN npm run build

FROM rust:1.99.1-bookworm AS server
WORKDIR /build
COPY rust-toolchain.toml ./
COPY shared/Cargo.toml shared/
COPY shared/src/ shared/src/
COPY server/Cargo.toml server/Cargo.lock server/
COPY server/migrations/ server/migrations/
COPY server/src/ server/src/
RUN cargo build --locked --release --manifest-path server/Cargo.toml --bin aether-server

FROM debian:bookworm-slim
WORKDIR /app
COPY --from=server /build/server/target/release/aether-server ./
COPY --from=server /build/server/migrations/ migrations/
COPY --from=admin /admin/dist/ admin/
ENV AETHER_ADMIN_DIR=/app/admin AETHER_LISTEN=0.0.0.0:8080
USER 65532:65532
EXPOSE 8080
ENTRYPOINT ["/app/aether-server"]
