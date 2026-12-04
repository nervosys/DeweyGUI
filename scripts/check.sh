#!/usr/bin/env bash
# Everything CI runs on a push, in the order that fails fastest.
#
# CONTRIBUTING has listed these commands for a while, and listing them is not
# the same as running them: this session pushed a red Test job once and a red
# Format job once, both of them things a local run would have caught in under
# a minute. One command is the difference.
#
#   scripts/check.sh          the fast gate: fmt, clippy, test, doc
#   scripts/check.sh --all    also the sibling crate and the benchmark
#                             workspaces, which live outside this workspace
#                             and which `cargo check` here never sees
#
# `--all` needs a warm target directory. On a cold one it dies part-way through
# whichever heavy build it reaches first, with exit 127 and no error message,
# and it looks exactly like a failing check. It is not: run it again and it gets
# further, and once the artifacts are cached it passes end to end.
#
# Observed twice, in different places — the release build of benches/comparative
# on one cold run, an example on the next, after a version bump invalidated
# everything. A first note here blamed the comparative build specifically; the
# pattern is any cold build big enough, not one target. Two runs is the whole
# workaround, though it is not always two: merging the `system-tray` branch
# in took three, because the new dependency tree had to be built before the
# run that finally finished. Run it until it passes; each pass gets further.
set -euo pipefail

cd "$(dirname "$0")/.."
export RUSTFLAGS="${RUSTFLAGS:--Dwarnings}"

run() {
    echo "── $*"
    "$@"
}

run cargo fmt --check
run cargo clippy --all-targets -- -D warnings
run cargo test
# Accessibility is off by default and must not rot; it also pulls a different
# egui feature set, which is where the version skew lives.
run cargo test --features accesskit
export RUSTDOCFLAGS="${RUSTDOCFLAGS:--Dwarnings}"
run cargo doc --no-deps

if [ "${1:-}" = "--all" ]; then
    # The features CI never built. `ws-transport`, `derive` and
    # `agpu-backend` are declared, documented and advertised in the roadmap,
    # and nothing compiled any of them on a push: they could have stopped
    # building at any point with nobody to notice.
    for feature in ws-transport derive agpu-backend; do
        run cargo clippy --features "$feature" --all-targets -- -D warnings
    done
    run cargo test --features derive
    run cargo test --features ws-transport

    # Needs GTK on Linux; on Windows and macOS it builds with no system
    # packages. It arrived as a whole feature with no job compiling it.
    if [ "$(uname -s)" != "Linux" ]; then
        run cargo test --features system-tray
    fi

    # Native dialogs: the Windows and macOS system dialogs, the XDG portal
    # on Linux. Nothing here opens one.
    run cargo clippy --features dialogs --all-targets -- -D warnings
    run cargo test --features dialogs

    # Desktop notifications. Nothing here shows one.
    run cargo clippy --features notifications --all-targets -- -D warnings
    run cargo test --features notifications

    # The phone backend: its headless half here, the device half compiled for
    # Android when cargo-ndk is installed and for iOS when the target is.
    run cargo clippy --features mobile --all-targets -- -D warnings
    run cargo test --features mobile
    if command -v cargo-ndk >/dev/null 2>&1; then
        run cargo ndk -t arm64-v8a -t x86_64 clippy --features mobile --lib -- -D warnings
    else
        echo "-- skipped: Android (cargo install cargo-ndk)"
    fi
    if rustup target list --installed 2>/dev/null | grep -q aarch64-apple-ios; then
        run cargo check --target aarch64-apple-ios --features mobile --lib
    else
        echo "-- skipped: iOS (rustup target add aarch64-apple-ios)"
    fi

    run cargo test --manifest-path agpu/Cargo.toml
    for bench in comparative scaffold; do
        run cargo check --all-targets --manifest-path "benches/$bench/Cargo.toml"
    done
    # Compiling a benchmark is not running one. These three assert something
    # before they time anything.
    run cargo run --release --bin allocs --manifest-path benches/comparative/Cargo.toml
    run cargo run --release --bin agent_loop --manifest-path benches/comparative/Cargo.toml
    run cargo run --release --bin agent_task --manifest-path benches/scaffold/Cargo.toml
    run cargo run --release --bin observation_cost --manifest-path benches/scaffold/Cargo.toml

    # Every windowed example, asked whether the interface it builds can be
    # operated. They were compiled and never run: three of them shipped with
    # widgets advertising actions that had no handler.
    for example in hello counter quickstart canvas_drawing chat showcase; do
        run cargo run --quiet --example "$example" -- --dewey-validate
    done

    # The agentic harness, the parts that cost nothing. Nine defects in it
    # have been found by paying for them; these are where the tenth is cheap.
    run python benches/agentic/runner/selftest.py
    run python benches/agentic/runner/selftest_drive.py
fi

echo
echo "All checks passed."
