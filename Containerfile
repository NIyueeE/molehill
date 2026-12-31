# Packages pre-built static musl binaries into a scratch image.
# Build context layout:
#   bin/<arch>/molehill            (arch = amd64, arm64, ...)
FROM scratch

# OCI labels: the release workflow passes the tag and commit as build args;
# the defaults keep a local build labelled rather than unlabelled.
ARG VERSION=dev
ARG REVISION=unknown
ARG SOURCE=https://github.com/NIyueEe/molehill
LABEL org.opencontainers.image.title="molehill" \
      org.opencontainers.image.description="A secure, stable, high-performance reverse proxy for NAT traversal, with transparent (L3) clients" \
      org.opencontainers.image.url="${SOURCE}" \
      org.opencontainers.image.source="${SOURCE}" \
      org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.revision="${REVISION}" \
      org.opencontainers.image.licenses="Apache-2.0"

WORKDIR /app
ARG TARGETARCH
COPY bin/${TARGETARCH}/molehill /app/molehill
USER 1000:1000
# The image has no shell and molehill has no server health endpoint, so this
# checks only that the binary executes (a liveness probe of the image, not of
# a listener). A client's own health is the status API, on its own listener.
HEALTHCHECK --interval=30s --timeout=5s --start-period=5s --retries=3 \
  CMD ["/app/molehill", "--version"]
ENTRYPOINT ["./molehill"]
