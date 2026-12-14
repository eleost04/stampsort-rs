.PHONY: runtime build test check windows
runtime:
	python3 scripts/runtime.py $$(uname -m) lib
build: runtime
	cargo build --locked --release
	mkdir -p dist/linux
	cp $${CARGO_TARGET_DIR:-target}/release/stampsort lib/libonnxruntime.so lib/ORT-*.txt README.md CHANGELOG.md LICENSE dist/linux/
	tar czf dist/stampsort-rs-linux-$$(uname -m).tar.gz -C dist/linux .
test: runtime
	cargo test --locked
check:
	cargo fmt --check
	cargo clippy --locked --all-targets -- -D warnings
windows:
	./scripts/package-windows.sh
