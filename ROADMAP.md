# zerho Roadmap

> **Current verified baseline:** `v1.1.0+` — 100% Safe Rust (`unsafe_code = "forbid"`), **75+ workspace tests passing** (including real-app E2E suite, WebSocket proxy E2E, and automated Chromium CDP E2E in CI), **100/100 Vektor repo hygiene**, neutral `zerho` vs `Vite` CI benchmarks, 1-line cross-platform installers (`install.sh`, `install.ps1`, Homebrew, Scoop), precompiled official WASM plugins, and public portal on `https://zerho.xyz`.

---

## Completed Foundation (`v0.1.0` – `v0.7.0`)

- [x] **Core Zero-Node Rust Architecture:** 9-crate workspace, `oxc`, `lightningcss`, `oxc_resolver`, `axum`/`tokio`/`notify`.
- [x] **Production Compiler:** Scope Hoisting (`oxc::semantic`), `oxc_minifier` + `oxc_mangler`, two-pass symbol tree-shaking, Source Maps v3, Shared Chunks + `<link rel="modulepreload">`, Library Mode (`[build.lib]`), `zerho build --watch`.
- [x] **Caching & Parallelism:** Embedded ACID `redb` cache (`zerho-cache.redb`), HTTP remote team cache (`cache.remote_url`/`remote_token`), `rayon` wave-parallel bundler.
- [x] **Security, Budgets & Optimization:** SHA-384 SRI, strict `dist/csp.json`, Secret Leak Guard, Gzip `[build.budgets]`, pure-Rust Brotli `.br` + `PreviewServer` negotiation, pure-Rust SVG & PNG/JPG → WebP optimizers, hardened SHA-pinned GitHub Actions (100/100).
- [x] **DX & Editor Support:** Granular `import.meta.hot`, native `oxc` React Fast Refresh, Shadow DOM Error Overlay, Dev Partial Bundling (`/@zerho/bundle`), `/__inspect`, native `tsconfig.json` `paths`, Barrel File Optimizer, `zerho check`, `dist/stats.html` Bundle Analyzer, `zerho init` (`zerho.schema.json`, `tsconfig.json`, `src/zerho-env.d.ts`), declarative `[plugins].wasm` (`wasmtime v29`), and reproducible `zerho bench` (`--json`, `--synthetic <N>`).

---

## `v0.8.0` – `v1.0.0` — Real-World npm, WASM Component Model & Public Launch *(Completed)*

- [x] **Deep `node_modules` CJS ↔ ESM Pre-Bundler** + **CSS `@import` / `url(...)` Rewriting** + **Multi-Page Apps (`[build.entries]`)** + **`zerho migrate`**.
- [x] **Web Workers & `.wasm` Imports** + **Full WASM Component Model (`zerho:plugin@0.1.0`)** + **SSR Edge Target (`--ssr`)** + **Live Treemap in `/__inspect`**.
- [x] **Public Neutral CI Benchmarks**, **1-Line Cross-Platform Installers**, **Real-App E2E Suite**, **`zerho cache-server`**, **Official WASM Framework Plugins (`vue-sfc`, `svelte`, `solid`)**, and **Native Zero-Node `zerho test`**.

---

## `v1.1.0` — Chromium-Verified React 19 Stack & Vite DX *(Completed)*

- [x] **Chromium-Verified React 19 + `react-dom` + `zustand` + `lucide-react`:** Real headless Chromium CDP verification in CI (`scripts/verify-chromium-e2e.mjs`) for both `zerho dev` and `zerho preview` (0 console errors, live click state transition).
- [x] **`"sideEffects": false` Barrel Optimizer & Dead CJS Env Pruning:** Cut real React 19 + Zustand + Lucide production bundles from 2,158 → 28 modules (**64.92 KB Brotli**).
- [x] **`[build].base` & `[build].empty_out_dir`** for subpath/CDN deployments and clean `dist/` builds.
- [x] **Vite `?raw` & `?url` Import Suffixes** across resolver, dev server, and production bundler.
- [x] **Upgraded `zerho test`:** Local module `import` resolution, `JsVal::Obj` + deep `toEqual`, and user-defined functions/arrows with lexical closures.
- [x] **Precompiled Official WASM Plugins** published directly alongside GitHub Releases.

---

## `v1.2.0` — Full Vite Parity, Live DevTools & Modular Engine *(Completed)*

- [x] **CSS Modules (`*.module.css`) Named + Default Exports:** `lightningcss` scoped class maps exported as both `export default` and `export const` across `zerho dev`, Scope Hoisting, and Registry builds.
- [x] **JSON Named Exports + Tree-Shaking (`import { version } from './package.json'`):** AST-accurate `json_to_esm` powered by `oxc_parser` with dead-key elimination in production builds.
- [x] **Vite `?inline` Import Suffix:** Inline compiled CSS (`./styles.css?inline`) and base64 data URIs (`./icon.svg?inline`) in both `dev` and `build`.
- [x] **Inline VLQ Source Maps v3 in `zerho dev`:** Real `oxc_codegen` line/column mappings attached as `//# sourceMappingURL=data:application/json;base64,...` for exact TypeScript/TSX debugging in DevTools.
- [x] **HTTP Body/Header Forwarding & Native WebSocket Proxy (`[server.proxy]`):** Pure-Rust RFC 6455 bidirectional WebSocket tunneling (`Upgrade: websocket`, `http://` & `ws://` targets) plus full HTTP POST/PUT/PATCH body forwarding.
- [x] **Modular `zerho-server` (`proxy.rs`, `preview.rs`) & Automated Release Tap Sync:** Extracted proxy and preview servers into focused modules and added automatic `glastor-core/homebrew-tap` formula sync in `.github/workflows/release.yml`.
- [x] **Expanded Chromium CDP E2E Gate:** Optional live HMR verification (`--hmr-file`) in `scripts/verify-chromium-e2e.mjs` alongside real React 19 + `?raw`/`?url`/`?inline` + CSS Modules + JSON named imports verification.

---

- [x] **Local Dev HTTPS (`[server.https]`):** Optional pure-Rust TLS (`tokio-rustls` + `ring`) listener for local `https://localhost` + `wss://` HMR testing.
- [x] **CSS Code-Splitting per Async Route Chunk:** Emit per-chunk CSS files alongside dynamic `import()` chunks with on-demand `<link rel="stylesheet">` injection.
- [x] **`redb v3` Migration & Zero-Dependency npm Launcher (`packaging/npm/`):** Upgraded workspace `redb` to v3 (`ReadableDatabase`), inherited workspace crate metadata (0 Cargo warnings), and scaffolded `@glastor/zerho`.

---

## Future Horizon (`v1.3.0+`)

- [ ] **Publish `zerho-cli` to `crates.io` & `@glastor/zerho` to npm** (requires maintainer registry tokens).
- [ ] **Built-in Self-Signed Dev Certificate Generator (`zerho dev --https`):** Zero-config ephemeral localhost TLS without manual PEM generation.
