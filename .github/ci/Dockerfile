# The machine CI's desktop jobs run on: the packages install.sh sets this machine up with
# (scripts/packages/), gtk4-layer-shell and Rust, installed once instead of in every job, and zstd for the
# jobs' caches. CI builds and publishes it when this file, the package lists or the layer-shell script
# change, tagged with their hash.
FROM ubuntu:24.04

ENV DEBIAN_FRONTEND=noninteractive
COPY scripts/packages /tmp/packages
RUN apt-get update && apt-get install -y patchelf zstd $(sed 's/#.*//' /tmp/packages/*.txt) \
    && rm -rf /var/lib/apt/lists/* /tmp/packages

# The app links gtk4-layer-shell from ~/.local/lib (src/desktop/build.rs), but jobs here run with their own
# HOME: it goes in /usr/local/lib instead, which Rust's linker (rust-lld) is told of, as it doesn't look there.
ENV LIBRARY_PATH=/usr/local/lib
COPY scripts/gtk4-layer-shell.sh /tmp/
RUN HOME=/tmp/layer-shell /tmp/gtk4-layer-shell.sh \
    && cp -a /tmp/layer-shell/.local/lib/libgtk4-layer-shell.so* /usr/local/lib/ && ldconfig \
    && rm -rf /tmp/layer-shell /tmp/gtk4-layer-shell.sh

ENV RUSTUP_HOME=/usr/local/rustup CARGO_HOME=/usr/local/cargo PATH=/usr/local/cargo/bin:$PATH
RUN curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --component clippy --no-modify-path \
    && curl -LsSf https://get.nexte.st/latest/linux | tar zxf - -C /usr/local/cargo/bin
