# The launcher's Linux build (an x86_64 AppImage: the Steam Deck and other distributions):
#   docker build --platform linux/amd64 -t xiv-launcher-linux tools/linux
#   docker run --rm --platform linux/amd64 -v "$PWD":/src -w /src xiv-launcher-linux tools/linux/appimage.sh
# Ubuntu 22.04: its glibc (2.35) is the oldest the AppImage then runs on.
FROM ubuntu:22.04
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates curl build-essential pkg-config file patchelf xdg-utils squashfs-tools \
    libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev libudev-dev libssl-dev \
 && rm -rf /var/lib/apt/lists/*
ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH=/opt/cargo/bin:$PATH
RUN curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable \
 && cargo install tauri-cli --version "^2" --locked
