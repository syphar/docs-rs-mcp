# Check formatting. Locally this also fixes it, but still fails so CI notices.
format:
    #!/usr/bin/env bash
    set -euo pipefail
    if ! cargo fmt --all -- --check >/dev/null; then
      echo "rust files weren't formatted, running cargo fmt" >&2
      cargo fmt --all
      exit 1
    fi

lint:
    cargo clippy --all-targets --all-features -- -D warnings

test:
    cargo nextest run --all-features --no-fail-fast
