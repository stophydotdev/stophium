# The scale bench and the stophium browser in one image, to run it on a machine of a set size.
# From the repository root:
#   docker build -f stophium/examples/scale/Dockerfile -t stophium-scale .
#   docker run --rm --security-opt seccomp=unconfined --cpus 1 --memory 2g --memory-swap 2g \
#     --shm-size 512m stophium-scale reads --header --reads 200 --concurrency 10 --browsers 1 \
#     --contexts 10 --block fast,images,fonts,media
# Docker's default seccomp profile blocks the user namespaces Chromium's sandbox needs; a Fly
# Machine, a Firecracker VM, applies none, so unconfined keeps the sandbox as it runs there.

FROM rust:1.100.1-bookworm AS build
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release -p stophium --example scale --bin stophium \
    && cp target/release/examples/scale target/release/stophium /usr/local/bin/ \
    && HOME=/root stophium install

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates fonts-liberation libasound2 libatk-bridge2.0-0 libatk1.0-0 \
        libatspi2.0-0 libcairo2 libcups2 libdbus-1-3 libdrm2 libexpat1 libgbm1 libglib2.0-0 \
        libnspr4 libnss3 libpango-1.0-0 libx11-6 libxcb1 libxcomposite1 libxdamage1 libxext6 \
        libxfixes3 libxkbcommon0 libxrandr2 \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /root/.cache/stophium/browser /opt/stophium
COPY --from=build /usr/local/bin/scale /usr/local/bin/scale
RUN ln -s /opt/stophium/*/chrome /usr/local/bin/stophium-chrome \
    && ! ldd /usr/local/bin/stophium-chrome | grep "not found" \
    && useradd --create-home bench
ENV STOPHIUM_CHROME=/usr/local/bin/stophium-chrome
USER bench
ENTRYPOINT ["scale"]
CMD ["reads", "--header"]
