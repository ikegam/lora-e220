SUBDIRS := rust
include ../mk/subdirs.mk

WASM := $(or $(CARGO_TARGET_DIR),rust/target)/wasm32-unknown-unknown/release/e220_web.wasm

all-local:
	install -C -m644 $(WASM) e220.wasm

check-local: all
	node --test lora.test.mjs

clean-local maintainer-clean-local:
	rm -f e220.wasm
