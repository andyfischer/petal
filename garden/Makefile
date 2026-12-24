# Garden — common developer commands.
# Run `make` or `make help` to see the available targets.

.DEFAULT_GOAL := help

CARGO_BIN := $(or $(CARGO_HOME),$(HOME)/.cargo)/bin

# garden resolves the GPP client binaries next to its own executable, so all of
# them go into the same (cargo) bin dir. `git-viewers` produces `git-log`
# (`:Git`); `garden-diff` is the one diff/review client (`:Diff`, `:Review*`,
# `:PR`, `garden diff`, `garden pr`). The list matches BUILTIN_GPP_APPS in
# garden-app/src/lib.rs and GARDEN_BINS in .github/workflows/release-garden.yml.
INSTALL_CRATES := garden-app gpp-apps/directory-browser gpp-apps/sqlite-browser \
	gpp-apps/git-viewers gpp-apps/garden-diff gpp-apps/main-menu

# Clients that `garden-diff` replaced. `install` drops any copies a previous
# install left behind so nothing stale sits on $PATH.
RETIRED_BINS := pr-browser git-diff

.PHONY: help build install

help: ## Show this help
	@echo "Garden — make targets:"
	@grep -E '^[a-zA-Z_-]+:.*?## .*$$' $(MAKEFILE_LIST) \
		| awk 'BEGIN {FS = ":.*?## "} {printf "  \033[36m%-20s\033[0m %s\n", $$1, $$2}'

build: ## Build the whole workspace (debug), including the GPP clients
	cargo build

install: ## Install garden and its GPP clients (release) into cargo's bin dir, and seed ~/.garden if it is missing
	@set -e; for crate in $(INSTALL_CRATES); do \
		echo "==> Installing $$crate (release) -> $(CARGO_BIN)"; \
		cargo install --path "$$crate" --force; \
	done
	@set -e; for retired in $(RETIRED_BINS); do \
		if [ -e "$(CARGO_BIN)/$$retired" ]; then \
			echo "==> Removing retired client $(CARGO_BIN)/$$retired (replaced by garden-diff)"; \
			rm -f "$(CARGO_BIN)/$$retired"; \
		fi; \
	done
	"$(CARGO_BIN)/garden" setup initialize-config-if-missing
	@echo "Done. Run 'garden' to open the GUI."
