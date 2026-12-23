#!/usr/bin/env bash
# Builds dist/sidequest-mail (x86_64, glibc >= 2.27) inside the old-glibc container.
# Usage: packaging/linux/build-binary.sh            (needs docker)
# Extra environment for restricted networks: DOCKER_BUILD_ARGS, DOCKER_RUN_ARGS, CARGO_OFFLINE=1.
set -euo pipefail
cd "$(dirname "$0")/../.."
mkdir -p dist
docker build ${DOCKER_BUILD_ARGS:-} -t sidequest-mail-build -f packaging/linux/Dockerfile.build packaging/linux
docker run --rm ${DOCKER_RUN_ARGS:-} -v "$PWD:/src" -e CARGO_TARGET_DIR=/src/target/linux-old-glibc sidequest-mail-build \
    cargo build --release --locked -p garden_ui ${CARGO_OFFLINE:+--offline}
install -m 755 target/linux-old-glibc/release/sidequest-mail dist/sidequest-mail
echo "built dist/sidequest-mail"
objdump -T dist/sidequest-mail | grep -o 'GLIBC_[0-9.]*' | sort -V -u | tail -1 | sed 's/^/needs at most /'
