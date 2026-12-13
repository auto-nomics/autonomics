# Repository Guidelines

## Project Structure

Autonomics is a Rust workspace with a React/TypeScript interface. The CLI lives in `apps/autonomics/`, the compute worker in `apps/autonomics-worker/`, and the Tauri shell in `apps/gui/src-tauri/`. Put GUI feature code in `apps/gui/src/features/` and static assets in `apps/gui/public/`.

Shared Rust code lives in `crates/`, including the runtime, gateway, and analysis nodes under `crates/node-bundles/`. Statistical algorithms live in `stat_crates/`. Use `fixtures/` for shared test inputs and each crate’s `tests/` directory for integration tests.

## Build and Local Development

Use the Rust toolchain pinned in `rust-toolchain.toml`. GUI CI uses Node.js 24. Run Cargo commands from the repository root.

- `cargo build --locked -p autonomics` builds the CLI with the checked-in dependency versions.
- `cargo run -p autonomics -- serve` starts the local gateway.
- From `apps/gui/`, run `npm ci`, then `npm run dev` to start Vite on port 1420.
- On a clean checkout or after a frontend change, run `npm run build:gateway` in `apps/gui/` before building the gateway/CLI. It type-checks, builds, and syncs the bundle to `crates/gateway/gui-dist/` (gitignored and not committed; CI builds it before running Cargo).

## Coding Style

Use four-space indentation in Rust, `snake_case` for functions and modules, and `PascalCase` for types. Run the CI checks with `cargo fmt --all --check` and `cargo clippy --workspace --locked -- -D warnings`.

In TypeScript, use two spaces, PascalCase component names, and kebab-case filenames such as `wiki-editor.tsx`. Import across GUI features through the target feature’s `index.ts`.

## Testing

Run the affected crate’s tests, for example `cargo test --locked -p dag-core`. Keep unit tests beside their implementation and name integration suites for the behavior they cover, such as `deseq2_migration.rs`. Run ignored tests when their external services, data, or credentials are available. CI specifies no numeric coverage threshold.

GUI browser tests use Playwright and descriptive filenames under `apps/gui/tests/`. For bibliography search, run `npx playwright install chromium` and `npm run test:bib-search` from `apps/gui/`.

## Commits and Pull Requests

Use a short imperative subject. History includes plain summaries and scoped prefixes such as `feat(wiki):` and `fix:`. In a pull request, explain the behavior change, list the checks you ran, link related issues when applicable, and include a screenshot for visible UI changes.
