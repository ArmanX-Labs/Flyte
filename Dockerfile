# ---------------------------------------------------
# Stage 1: Build Frontend Assets (Vite / React)
# ---------------------------------------------------
FROM node:22-alpine AS frontend-builder
WORKDIR /app/frontend

COPY frontend/package*.json ./
RUN npm ci

COPY frontend/ ./
RUN npm run build

# ---------------------------------------------------
# Stage 2: Build Headless Rust Backend (amd64 + arm64)
# ---------------------------------------------------
FROM rust:1-bookworm AS backend-builder
WORKDIR /app

# Pre-cache crates dependencies with headless (--no-default-features) build
COPY Cargo.toml Cargo.lock build.rs ./
RUN mkdir -p src && \
    echo "fn main() {}" > src/main.rs && \
    cargo build --release --no-default-features || true

# Build actual headless server binary (no Tauri / WebKit / GTK)
COPY src/ ./src/
RUN touch src/main.rs && cargo build --release --no-default-features

# ---------------------------------------------------
# Stage 3: Minimal Runtime Container
# ---------------------------------------------------
FROM debian:bookworm-slim AS runner

RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    libssl3 \
    curl \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app

COPY --from=backend-builder /app/target/release/mycloud /app/mycloud
COPY --from=frontend-builder /app/frontend/dist /app/frontend/dist

ENV SERVER_ONLY=1
ENV PORT=3000
ENV DATA_DIR=/app/data
ENV FRONTEND_DIST=/app/frontend/dist

VOLUME ["/app/data"]

EXPOSE 3000

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
  CMD curl -fsS http://127.0.0.1:3000/api/health || exit 1

CMD ["/app/mycloud"]
