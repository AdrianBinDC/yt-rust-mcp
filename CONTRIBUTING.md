# Contributing to yt-rust-mcp

Thanks for contributing! `yt-rust-mcp` is intentionally small, read-only, and boring by design. Please read [`docs/SCOPE.md`](./docs/SCOPE.md) before opening a pull request.

## Scope & design rails

- **Read-only, public data, API key only.** Do not add writes, OAuth flows, comments, subscriptions, live chat, or video/media downloads.
- **Refuse, never strip.** If a caller passes an OAuth or content-owner parameter, return a clear tool error rather than silently dropping it.
- **Keep stateful apps outside this repo.** Favorites lists, topic databases, and summarizers belong in a separate companion service that calls `yt-rust-mcp`.
- **Keep prompts and config outside code.** Settings belong in `config/*.toml`, server/tool prompts in `prompts/`, and secrets in environment variables. Every tool description must state when to use, when not to use, and which quota counter it spends.
- **Cache-first & O(1) SQLite reads.** Check SQLite before any live call, enforce local daily quota budgets before hitting YouTube, and never cache transient error bodies.
- **Logs go to stderr only.** Never write logs to stdout (stdio MCP framing) and never log `YOUTUBE_API_KEY`.

## Local development setup

1. Install the Rust toolchain pinned in `rust-toolchain.toml` (`https://rustup.rs`).
2. Clone the repo and run the fixture-only test suite (no API key or internet required):

```bash
cargo test --all-targets
```

3. For manual smoke testing against YouTube, copy `.env.example` to `.env`, set `YOUTUBE_API_KEY`, and follow [`docs/SETUP.md`](./docs/SETUP.md). Never commit `.env`.

## Testing policy

Read [`docs/TESTING.md`](./docs/TESTING.md) before adding tests:

- **Fixtures only — zero live network calls in `cargo test`.** Load synthetic JSON/text fixtures from `fixtures/youtube/` and inject fake/mock transports.
- **Deterministic.** Use fixed clocks and fixed budgets for TTL expiration, quota exhaustion, and `America/Los_Angeles` day rollover tests.
- **Cover failure paths.** Test validation/refusal, unknown/OAuth arguments, empty results, mid-chain quota exhaustion, and Google error redaction (no API key leakage).

## Required checks before opening a PR

GitHub Actions CI runs all of the following checks on every PR:

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
```

Also validate any edited config, fixture, or doc files:

- **JSON:** `python3 -m json.tool <file> >/dev/null` on all `*.json` files
- **TOML:** `taplo fmt --check && taplo lint` (follows `taplo.toml`)
- **Markdown:** conforms to `.markdownlint-cli2.yaml`
- **Dockerfile / workflows:** `hadolint`, `actionlint`, `yamllint` when touching `Dockerfile` or `.github/`

## Pull request guidelines

- Keep PRs focused on a single issue or enhancement and reference the issue (e.g., `Closes #123`).
- Update [`docs/SCOPE.md`](./docs/SCOPE.md), [`docs/QUOTA.md`](./docs/QUOTA.md), [`docs/TESTING.md`](./docs/TESTING.md), and `prompts/` whenever adding or changing a tool or default config value.
- Summarize what changed and list the exact checks/tests you ran in the PR description.

## Releases

To cut a release, bump `version` in `Cargo.toml` (and update `Cargo.lock`, `README.md`, and `docs/README.md`), then open and merge a PR to `main`. Merging to `main` triggers `.github/workflows/release.yml`, which runs `cargo fmt`, `cargo clippy`, and `cargo test --all-targets --locked` before creating the `vX.Y.Z` tag and GitHub Release automatically.
