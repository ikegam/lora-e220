# Needs: rustup target add wasm32-unknown-unknown
all:
	cargo build --release --target wasm32-unknown-unknown

check:
	cargo test

install:

clean maintainer-clean:
	cargo clean

.PHONY: all check install clean maintainer-clean
