CARGO ?= cargo
CLIENT ?= all
PREFIX ?= $(HOME)/.local/bin

HARNESSES := openclaude opencodex opencode qwencode pi omp dsh hermes vibe

.PHONY: test clippy build install install-bins clean

test:
	$(CARGO) test --workspace

clippy:
	$(CARGO) clippy --workspace --all-targets

build:
	$(CARGO) build --release --workspace

install-bins: build
	mkdir -p "$(PREFIX)"
	@if [ "$(CLIENT)" = "all" ]; then \
		for b in llm-harnesses openclaude opencodex opencode opencode2 qwencode qwen pi omp dsh dsh-web hermes vibe vibe-acp; do \
			install -m 0755 "target/release/$$b" "$(PREFIX)/$$b"; \
		done; \
	else \
		install -m 0755 "target/release/$(CLIENT)" "$(PREFIX)/$(CLIENT)"; \
	fi
	@echo "Installed standalone Rust harness binaries into $(PREFIX)"

install: install-bins
	@if [ "$(CLIENT)" = "all" ]; then \
		"$(PREFIX)/llm-harnesses" install all; \
	else \
		"$(PREFIX)/$(CLIENT)" install; \
	fi

clean:
	$(CARGO) clean
