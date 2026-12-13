# The machine CI's desktop jobs run on: what the app and its tests need (GTK 4, gtk4-layer-shell, an X
# display and accessibility bus for the black-box tests, bubblewrap for the agents' sandboxes) and Rust,
# installed once instead of in every job. CI builds and publishes it when this file or the layer-shell
# script changes, tagged with their hash.
FROM ubuntu:24.04

ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y \
        build-essential ca-certificates curl git pkg-config zstd \
        libgtk-4-dev meson ninja-build \
        xvfb xauth at-spi2-core dbus-x11 python3-gi gir1.2-atspi-2.0 gir1.2-gtk-3.0 libglib2.0-bin jq python3-xlib x11-utils \
        bubblewrap \
    && rm -rf /var/lib/apt/lists/*

# The app links gtk4-layer-shell from ~/.local/lib (src/desktop/build.rs), but jobs here run with their own
# HOME: it goes in /usr/local/lib instead, which Rust's linker (rust-lld) is told of, as it doesn't look there.
ENV LIBRARY_PATH=/usr/local/lib
COPY scripts/gtk4-layer-shell.sh /tmp/
RUN HOME=/tmp/layer-shell /tmp/gtk4-layer-shell.sh \
    && cp -a /tmp/layer-shell/.local/lib/libgtk4-layer-shell.so* /usr/local/lib/ && ldconfig \
    && rm -rf /tmp/layer-shell /tmp/gtk4-layer-shell.sh

ENV RUSTUP_HOME=/usr/local/rustup CARGO_HOME=/usr/local/cargo PATH=/usr/local/cargo/bin:$PATH
RUN curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --component clippy --no-modify-path
