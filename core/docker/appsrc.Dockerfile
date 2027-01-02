# Flathub-source test image: a real libflatpak against a local file:// repo.
# Build from the repository root (the network is used at build time only):
#   docker build -f core/docker/appsrc.Dockerfile -t pikko-appsrc .
#   docker run --rm --network none pikko-appsrc
FROM ubuntu:26.04

ENV DEBIAN_FRONTEND=noninteractive CARGO_HOME=/opt/cargo RUSTUP_HOME=/opt/rustup \
    PATH=/opt/cargo/bin:$PATH
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      ca-certificates curl build-essential pkg-config \
      flatpak libflatpak-dev ostree appstream appstream-compose \
      python3 time libglib2.0-bin dbus \
 && rm -rf /var/lib/apt/lists/*
RUN curl --proto '=https' --tlsv1.2 -sSf --retry 5 --retry-all-errors --connect-timeout 30 https://sh.rustup.rs -o /tmp/rustup.sh && sh /tmp/rustup.sh -y --profile minimal --default-toolchain 1.93.1

WORKDIR /src
COPY core/Cargo.toml core/Cargo.lock core/
COPY core/pikko-appsrc core/pikko-appsrc
COPY core/pikko-appsrc-helper core/pikko-appsrc-helper
# The workspace names other members; a build of two crates needs only these two, so
# keep the manifest honest for this image.
RUN sed -i 's/^members = .*/members = ["pikko-appsrc", "pikko-appsrc-helper"]/' core/Cargo.toml
# Build the helper with test hooks (this image only; test-hooks is never in a package).
RUN cd core && cargo build --release -p pikko-appsrc-helper --features test-hooks \
 && install -m 0755 target/release/pikko-appsrc-helper /usr/local/bin/pikko-appsrc-helper
# The Ubuntu source's tests, built here and run against a fake PackageKit on a real private bus.
RUN cd core && cargo test --release -p pikko-appsrc-helper --test packagekit --no-run --message-format=json \
      | python3 -c "import sys,json; [print(m['executable']) for m in map(json.loads, sys.stdin) if m.get('reason')=='compiler-artifact' and m.get('executable') and m['target']['name']=='packagekit']" \
      | tail -n 1 | xargs -I{} install -m 0755 {} /usr/local/bin/packagekit-test
# The Snap source's tests: a fake snapd (python3) on a unix socket, recorded fixtures, no network.
RUN cd core && cargo test --release -p pikko-appsrc-helper --test snap --no-run --message-format=json \
      | python3 -c "import sys,json; [print(m['executable']) for m in map(json.loads, sys.stdin) if m.get('reason')=='compiler-artifact' and m.get('executable') and m['target']['name']=='snap']" \
      | tail -n 1 | xargs -I{} install -m 0755 {} /usr/local/bin/snap-test
COPY core/docker/appsrc-test.sh /usr/local/bin/appsrc-test.sh
RUN chmod +x /usr/local/bin/appsrc-test.sh && useradd -m tester
# The fixture repo is built at build time so the run needs no network.
RUN /src/core/pikko-appsrc-helper/tests/fixture/make-repo.sh /opt/fixture
USER tester
ENTRYPOINT ["/usr/local/bin/appsrc-test.sh"]
