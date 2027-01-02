FROM debian:trixie-slim AS txd
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl gcc libc6-dev make \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /ztools
RUN curl -fsSL --retry 3 -o ztools.tar.gz https://ifarchive.org/if-archive/infocom/tools/ztools/ztools731.tar.gz \
    && echo "be5417d3f7c202bf3c289c0c9d851244e14e83db5f54ae47cf9f00503ba13578  ztools.tar.gz" | sha256sum -c \
    && tar xzf ztools.tar.gz && make CC="gcc -std=gnu89 -w" txd

FROM debian:trixie-slim AS zilf
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl && rm -rf /var/lib/apt/lists/*
WORKDIR /zilf
RUN curl -fsSL --retry 3 -o zilf.tar.gz \
        https://github.com/taradinoc/zilf/releases/download/1.10/zilf-1.10.0-linux-x64.tar.gz \
    && echo "7a758d76c164209e7e58101f4fb358a789b78b38f08a9be41db58f8fa8561d79  zilf.tar.gz" | sha256sum -c \
    && tar xzf zilf.tar.gz --strip-components=1 zilf-1.10.0-linux-x64/bin

FROM zilf AS zil-fixtures
ENV DOTNET_SYSTEM_GLOBALIZATION_INVARIANT=1 PATH=/zilf/bin:$PATH
WORKDIR /opt/zil-fixtures
COPY tests/fixtures/*.zil ./
RUN --network=none set -e; set -- *.zil; n=0; start=$(date +%s); \
    for f do \
        n=$((n+1)); echo "[$n/$#] $f (+$(($(date +%s)-start))s)"; \
        zilf "$f" --asm-options=-s,000000; \
        test -s "${f%.zil}.z3"; \
    done; rm -f *.zap

FROM rust:slim-trixie AS tools
RUN apt-get update && apt-get install -y --no-install-recommends frotz inform6-compiler python3-venv && rm -rf /var/lib/apt/lists/*
RUN rustup component add clippy llvm-tools-preview rustfmt && cargo install --locked cargo-llvm-cov
COPY --from=txd /ztools/txd /usr/local/bin/
COPY --from=zilf /zilf/bin /opt/zilf/bin
ENV DOTNET_SYSTEM_GLOBALIZATION_INVARIANT=1
ENV PATH=/venv/bin:/opt/zilf/bin:$PATH
WORKDIR /src
COPY pyproject.toml ./
COPY tests/stories.toml tests/
RUN python3 -m venv /venv && python3 -c "import tomllib; p = tomllib.load(open('pyproject.toml', 'rb'))['project']; \
print('\n'.join(p['dependencies'] + p['optional-dependencies']['dev']))" >/requirements.txt \
    && pip install --no-cache-dir -r /requirements.txt && fixturecache fetch tests/stories.toml

FROM tools AS manifests
COPY Cargo.toml Cargo.lock ./
COPY python/Cargo.toml python/
RUN mkdir -p src python/src tests && touch src/lib.rs python/src/lib.rs && echo 'fn main() {}' >src/main.rs && cargo fetch --locked

FROM manifests AS sources
COPY . .

# All that the tests depend on, without the optimization of whole programs, of which there are many.
FROM manifests AS dependencies
ENV CARGO_PROFILE_RELEASE_LTO=off
RUN cargo clippy --locked --workspace --all-targets && cargo llvm-cov --release --locked --no-report

FROM sources AS wheel
RUN maturin build --release --locked --out /wheels

# The wheel alone, with nothing but what it says it depends on.
FROM python:3.12-slim-trixie AS bare
WORKDIR /src
COPY --from=wheel /wheels /wheels
COPY pyproject.toml tools/bare_imports.py ./
RUN pip install --no-cache-dir /wheels/*.whl && pip check && python bare_imports.py >/bare.txt

FROM dependencies AS test
ENV DEZORKIFY_ZIL_FIXTURES=/opt/zil-fixtures
COPY --from=zil-fixtures /opt/zil-fixtures ${DEZORKIFY_ZIL_FIXTURES}
COPY . .
# Cargo goes by the time of a file, and those of the empty sources are later.
RUN find . -name target -prune -o -name '*.rs' -exec touch {} + && cargo fmt --all --check && cargo clippy --locked --workspace --all-targets -- -D warnings
RUN cargo llvm-cov --release --locked --fail-under-lines 85.01 -- --include-ignored
COPY --from=wheel /wheels /wheels
COPY --from=bare /bare.txt /bare.txt
ENV OMP_NUM_THREADS=2 MKL_NUM_THREADS=2 OPENBLAS_NUM_THREADS=2 RAYON_NUM_THREADS=2
RUN pip install --no-cache-dir --no-deps /wheels/*.whl \
    && black --check python tools && pylint python tools && pysayme check --behaviour \
    && lint-imports && deptry python \
    && find . -name target -prune -o -type f -print | python tools/manifests.py \
    && pytest -p no:pysayme -n auto --dist=worksteal --cov --cov-report=term --cov-fail-under=85.01
