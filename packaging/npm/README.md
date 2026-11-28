# `@glastor/zerho`

Zero-dependency npm launcher for **[zerho](https://zerho.xyz)** — the Zero-Node, 100% Safe Rust frontend dev server, test runner, and production bundler.

## Usage

```bash
npx @glastor/zerho init my-app
npx @glastor/zerho dev
npx @glastor/zerho build
```

On first run, this launcher downloads the precompiled native `zerho` binary matching your OS/architecture from [GitHub Releases](https://github.com/glastor-core/jester/releases), verifies its SHA-256 digest against the release `.sha256` file, and caches it locally.
