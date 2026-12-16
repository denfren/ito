FROM docker.io/library/archlinux:latest

RUN pacman -Syu --noconfirm --disable-sandbox --needed rust cargo-nextest gcc git just go \
 && pacman -Scc --noconfirm

COPY crates/hclito/tests/conformance/fetch-real-world.sh /tmp/fetch-real-world.sh
RUN sh /tmp/fetch-real-world.sh /opt/corpus && rm /tmp/fetch-real-world.sh

ENV GOPATH=/opt/go GOCACHE=/opt/gocache GOFLAGS=-mod=mod
COPY crates/hclito/tests/conformance/reference/go.mod crates/hclito/tests/conformance/reference/go.sum /tmp/ref/
RUN cd /tmp/ref && go mod download && rm -rf /tmp/ref

ENV CARGO_HOME=/cache/cargo \
    CARGO_TARGET_DIR=/cache/target \
    CARGO_TERM_COLOR=always \
    HCLITO_CORPUS=/opt/corpus \
    ITO_FULL=1
WORKDIR /work
CMD ["bash"]
