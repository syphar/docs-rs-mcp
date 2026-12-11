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

# Time warm CLI calls (cached docs) on small and very large crates.
bench:
    cargo build --release
    hyperfine -N --warmup 1 --runs 8 \
      -n "tokio get-item" "target/release/docs-rs-mcp get-item tokio 1.54.1 tokio::sync::Mutex::lock --verbosity signature" \
      -n "axum search" "target/release/docs-rs-mcp search-items axum 0.8.9 --query Router --limit 3" \
      -n "futures search" "target/release/docs-rs-mcp search-items futures 0.3.31 --query join_all --limit 3" \
      -n "clap search" "target/release/docs-rs-mcp search-items clap 4.5.53 --query Parser --limit 3" \
      -n "bevy search" "target/release/docs-rs-mcp search-items bevy 0.20.1 --query Query --limit 1" \
      -n "winapi get-item" "target/release/docs-rs-mcp get-item winapi 0.3.9 winapi::um::winuser::MessageBoxW --verbosity signature" \
      -n "aws-sdk-ec2 get-item" "target/release/docs-rs-mcp get-item aws-sdk-ec2 1.289.0 aws_sdk_ec2::Client::describe_instances --verbosity signature"
