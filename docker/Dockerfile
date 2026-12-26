FROM debian:trixie-slim
LABEL org.opencontainers.image.source=https://github.com/stophydotdev/stophium
COPY docker/requirements.txt docker/no-http.cjs /opt/stophwright/
RUN apt-get update \
  && apt-get install -y --no-install-recommends ca-certificates python3-venv socat tini xz-utils \
    libasound2t64 libatk-bridge2.0-0t64 libatk1.0-0t64 libatspi2.0-0t64 libcups2t64 libdbus-1-3 \
    libegl1 libgbm1 libgtk-3-0t64 libnss3 libspeechd2 libxss1 \
    fonts-dejavu-core fonts-liberation fonts-noto-cjk fonts-noto-color-emoji fonts-noto-core \
  && rm -rf /var/lib/apt/lists/* \
  && python3 -m venv /opt/stophwright \
  && /opt/stophwright/bin/pip install --no-cache-dir --require-hashes -r /opt/stophwright/requirements.txt \
  && useradd -m stophium
ARG TARGETARCH VERSION
COPY dist/stophium-${VERSION}-linux-*.tar.xz /tmp/
RUN arch=$([ "$TARGETARCH" = amd64 ] && echo x64 || echo "$TARGETARCH") \
  && mkdir /opt/stophium \
  && tar -xJf "/tmp/stophium-$VERSION-linux-$arch.tar.xz" -C /opt/stophium --strip-components=1 \
  && rm /tmp/*.tar.xz \
  && ln -s /opt/stophium/chrome /usr/local/bin/chrome
COPY docker/serve /usr/local/bin/serve
USER stophium
EXPOSE 9222
ENTRYPOINT ["tini", "-g", "--"]
CMD ["serve"]
