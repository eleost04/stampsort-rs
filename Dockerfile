FROM rust:1.100-trixie AS build
WORKDIR /build
COPY Cargo.toml Cargo.lock build.rs ./
COPY src src/
COPY assets assets/
COPY models models/
COPY tests tests/
COPY winres winres/
RUN cargo build --locked --release -j 2

FROM python:3.13-slim-trixie AS ort
COPY scripts/runtime.py /runtime.py
RUN python /runtime.py "$(uname -m)" /runtime

FROM debian:trixie-slim
WORKDIR /app
COPY --from=build /build/target/release/stampsort /app/
COPY --from=ort /runtime/ /app/
COPY LICENSE /app/
RUN mkdir -p /data && chown 65532:65532 /data
USER 65532:65532
ENV STAMPSORT_ADDR=0.0.0.0:8930 STAMPSORT_DATA=/data
EXPOSE 8930
HEALTHCHECK --interval=30s --timeout=5s CMD ["/app/stampsort","healthcheck"]
ENTRYPOINT ["/app/stampsort"]
CMD ["web"]
