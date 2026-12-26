FROM debian:trixie-slim AS txd
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl gcc libc6-dev make \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /ztools
RUN curl -fsSL --retry 3 -o ztools.tar.gz https://ifarchive.org/if-archive/infocom/tools/ztools/ztools731.tar.gz \
    && echo "be5417d3f7c202bf3c289c0c9d851244e14e83db5f54ae47cf9f00503ba13578  ztools.tar.gz" | sha256sum -c \
    && tar xzf ztools.tar.gz && make CC="gcc -std=gnu89 -w" txd

FROM rust:slim-trixie AS tools
RUN apt-get update && apt-get install -y --no-install-recommends frotz inform6-compiler python3-venv && rm -rf /var/lib/apt/lists/*
RUN rustup component add clippy llvm-tools-preview rustfmt && cargo install --locked cargo-llvm-cov
COPY --from=txd /ztools/txd /usr/local/bin/
ENV PATH=/venv/bin:$PATH
WORKDIR /src
COPY requirements-dev.txt ./
COPY tests/stories.toml tests/
RUN python3 -m venv /venv && pip install --no-cache-dir -r requirements-dev.txt && fixturecache fetch tests/stories.toml

FROM tools AS test
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && touch src/lib.rs && echo 'fn main() {}' >src/main.rs && cargo fetch --locked
COPY . .
RUN cargo fmt --check && cargo clippy --locked --all-targets -- -D warnings
RUN cargo llvm-cov --release --locked --fail-under-lines 85.01 -- --include-ignored
