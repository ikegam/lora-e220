all:
	cargo build --release

check:
	cargo test

install:
	./install.sh

# Attacks a running `net` with a made-up modem and stations. About a minute.
edge: all
	edge/run.sh

clean maintainer-clean:
	cargo clean

.PHONY: all check edge install clean maintainer-clean
