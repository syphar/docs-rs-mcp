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

# Time warm CLI calls (cached docs) on small and very large crates. The cache
# starts empty on every run and hyperfine's warmup fills it.
bin := "target/release/docs-rs-mcp"

bench:
    #!/usr/bin/env bash
    set -euo pipefail
    cargo build --release
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT

    # A config dir too: a `cache_dir` in the user's config.toml would win.
    # shortcut: `directories` ignores XDG on macOS; isolate there if needed.
    export XDG_CACHE_HOME="$tmp/cache" XDG_CONFIG_HOME="$tmp/config"
    hyperfine -N --warmup 1 --runs 8 \
      "{{bin}} get-item tokio 1.54.1 tokio::sync::Mutex::lock --verbosity signature" \
      "{{bin}} search-items axum 0.8.9 --query Router --limit 3" \
      "{{bin}} search-items futures 0.3.31 --query join_all --limit 3" \
      "{{bin}} search-items clap 4.5.53 --query Parser --limit 3" \
      "{{bin}} search-items bevy 0.20.1 --query Query --limit 1" \
      "{{bin}} get-item winapi 0.3.9 winapi::um::winuser::MessageBoxW --verbosity signature" \
      "{{bin}} get-item aws-sdk-ec2 1.289.0 aws_sdk_ec2::Client::describe_instances --verbosity signature"
