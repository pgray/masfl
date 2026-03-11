.PHONY: list build release test fmt clean install uninstall lint all ready

list:
	@echo "Available targets:"
	@echo "  build      - cargo build"
	@echo "  release    - cargo build --release"
	@echo "  test       - cargo test"
	@echo "  fmt        - cargo fmt"
	@echo "  lint       - cargo check, fmt --check, clippy"
	@echo "  clean      - cargo clean"
	@echo "  install    - install binary + systemd service"
	@echo "  uninstall  - remove binary + systemd service"
	@echo "  ready      - fmt, lint, test"
	@echo "  all        - fmt, lint, test, build"

build:
	cargo build

release:
	cargo build --release

test:
	cargo test

fmt:
	cargo fmt

lint:
	cargo check
	cargo fmt -- --check
	cargo clippy -- -D warnings

clean:
	cargo clean

install: release
	sudo install -m 755 target/release/masfl /usr/local/bin/masfl
	sudo install -m 644 masfl.service /etc/systemd/system/masfl.service
	sudo systemctl daemon-reload
	@echo "Installed. Enable with: sudo systemctl enable --now masfl"

uninstall:
	-sudo systemctl stop masfl
	-sudo systemctl disable masfl
	-sudo rm -f /usr/local/bin/masfl
	-sudo rm -f /etc/systemd/system/masfl.service
	sudo systemctl daemon-reload
	@echo "Uninstalled."

ready: fmt lint test

all: fmt lint test build
