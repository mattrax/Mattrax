# syntax=docker/dockerfile:1
#
# Runtime image for the Mattrax server.
#
# The release workflow cross-compiles the Linux binaries in the build job and
# passes them in the build context (dist/docker):
#
#   linux-amd64/mattrax
#   linux-arm64/mattrax
#   data/README.md
#
# Nothing is compiled here, so the same Dockerfile builds both architectures
# without emulation. The binary still targets glibc 2.17, which distroless's
# Debian 12 runtime satisfies.

ARG TARGETARCH
FROM gcr.io/distroless/cc-debian12:nonroot@sha256:9dac0a79194e45a7da0158a9c6da57b217585af0786db3845d1f0ec1a0dd182f

ARG TARGETARCH
ARG MATTRAX_VERSION=0.1.0
ARG MATTRAX_REVISION=unknown
ARG MATTRAX_CREATED=unknown

LABEL org.opencontainers.image.title="Mattrax" \
      org.opencontainers.image.description="Mattrax HTTP server for managing devices." \
      org.opencontainers.image.authors="Mattrax" \
      org.opencontainers.image.url="https://mattrax.app" \
      org.opencontainers.image.source="https://github.com/mattrax/Mattrax" \
      org.opencontainers.image.documentation="https://github.com/mattrax/Mattrax/blob/main/apps/mattrax/README.md" \
      org.opencontainers.image.licenses="AGPL-3.0-only" \
      org.opencontainers.image.version="${MATTRAX_VERSION}" \
      org.opencontainers.image.revision="${MATTRAX_REVISION}" \
      org.opencontainers.image.created="${MATTRAX_CREATED}" \
      org.opencontainers.image.base.name="gcr.io/distroless/cc-debian12:nonroot"

COPY --chmod=0755 linux-${TARGETARCH}/mattrax /usr/local/bin/mattrax

# The server defaults to SQLite and filesystem storage under /opt/mattrax in
# release builds. Prepare the directory owned by distroless's nonroot user so
# the volume is writable without running the server as root.
COPY --chown=65532:65532 data/ /opt/mattrax/
WORKDIR /opt/mattrax
USER 65532:65532

EXPOSE 9005
VOLUME ["/opt/mattrax"]

# Distroless has no shell or curl, so the binary probes its own health endpoint.
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
  CMD ["/usr/local/bin/mattrax", "healthcheck"]

ENTRYPOINT ["/usr/local/bin/mattrax"]
CMD ["serve"]
