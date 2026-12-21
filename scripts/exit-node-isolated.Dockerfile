# Isolated Exit Node E2E tooling image.
#
# Build:
#   docker build --platform linux/$(uname -m | sed 's/x86_64/amd64/;s/aarch64/arm64/') \
#     -f scripts/exit-node-isolated.Dockerfile -t meshvia-e2e:alpine .
#
# The harness binary is cross-compiled with cargo-zigbuild and mounted from the
# repository at run time; it is not copied into the image.
FROM alpine:3.20
RUN apk add --no-cache iproute2 iptables curl python3
