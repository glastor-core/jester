use std::fs;
use std::path::{Path, PathBuf};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use zerho_bundler::Bundler;
use zerho_config::ZerhoConfig;
use zerho_core::Framework;
use zerho_server::{DevServer, PreviewServer};

fn make_temp_app(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("zerho-e2e-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("src")).expect("create src dir");
    dir
}

async fn spawn_router(router: axum::Router) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind ephemeral port");
    let addr = listener.local_addr().expect("local addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    addr
}

async fn http_get(addr: std::net::SocketAddr, path: &str, extra_headers: &str) -> String {
    let mut stream = TcpStream::connect(addr).await.expect("connect server");
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n{extra_headers}\r\n"
    );
    stream
        .write_all(req.as_bytes())
        .await
        .expect("write http request");
    let mut buf = Vec::new();
    stream
        .read_to_end(&mut buf)
        .await
        .expect("read http response");
    String::from_utf8_lossy(&buf).into_owned()
}

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::write(path, content).expect("write fixture file");
}

fn is_js_chunk(file_name: &str) -> bool {
    Path::new(file_name)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("js"))
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn e2e_react19_dev_hmr_and_preview_brotli() {
    let root = make_temp_app("react19");
    write_file(
        &root.join("index.html"),
        "<!doctype html><html><head><title>React 19 E2E</title></head>\
         <body><div id=\"root\"></div><script type=\"module\" src=\"/src/main.tsx\"></script></body></html>",
    );
    write_file(
        &root.join("node_modules/react/package.json"),
        "{\"name\":\"react\",\"version\":\"19.0.0\",\"main\":\"index.js\",\"exports\":{\".\":\"./index.js\",\"./jsx-runtime\":\"./jsx-runtime.js\",\"./jsx-dev-runtime\":\"./jsx-runtime.js\"}}",
    );
    write_file(
        &root.join("node_modules/react/index.js"),
        "export function render(el) { return el; }\n",
    );
    write_file(
        &root.join("node_modules/react/jsx-runtime.js"),
        "export function jsx(type, props) { return { type, props }; }\n\
         export function jsxs(type, props) { return { type, props }; }\n\
         export function jsxDEV(type, props) { return { type, props }; }\n",
    );
    write_file(
        &root.join("src/styles.module.css"),
        ".badge { color: #f97316; font-weight: 700; }\n",
    );
    write_file(
        &root.join("src/lazy.tsx"),
        "export default function LazyPanel() { return <section>Lazy React 19</section>; }\n",
    );
    write_file(
        &root.join("src/main.tsx"),
        "import styles from './styles.module.css';\n\
         import { render } from 'react';\n\
         export function App() {\n\
           return <main className={styles.badge}>React 19 E2E</main>;\n\
         }\n\
         export async function loadLazy() { return import('./lazy'); }\n\
         render(<App />);\n",
    );

    let mut cfg = ZerhoConfig::default();
    cfg.project.root.clone_from(&root);
    cfg.project.entry = PathBuf::from("src/main.tsx");
    cfg.project.framework = Framework::React;
    cfg.build.brotli = true;
    cfg.security.sri = true;
    cfg.security.csp = true;

    // 1. Live DevServer checks (HTML, TSX + Fast Refresh, Partial Bundle, /__inspect Treemap, WS HMR)
    let dev = DevServer::new(cfg.clone());
    let dev_addr = spawn_router(dev.router()).await;

    let html = http_get(dev_addr, "/", "").await;
    assert!(html.starts_with("HTTP/1.1 200"), "GET / failed: {html}");
    assert!(html.contains("/@zerho/client"), "missing HMR client script");

    let tsx = http_get(dev_addr, "/src/main.tsx", "").await;
    assert!(
        tsx.starts_with("HTTP/1.1 200"),
        "GET /src/main.tsx failed: {tsx}"
    );
    assert!(
        tsx.contains("$RefreshReg$") || tsx.contains("jsx"),
        "expected compiled JSX / React Fast Refresh in /src/main.tsx: {tsx}"
    );

    let bundle = http_get(dev_addr, "/@zerho/bundle", "").await;
    assert!(
        bundle.starts_with("HTTP/1.1 200"),
        "GET /@zerho/bundle failed: {bundle}"
    );

    let inspect = http_get(dev_addr, "/__inspect", "").await;
    assert!(
        inspect.starts_with("HTTP/1.1 200") && inspect.contains("Treemap"),
        "GET /__inspect missing Live Treemap UI"
    );

    let inspect_api = http_get(dev_addr, "/__inspect/api", "").await;
    assert!(
        inspect_api.starts_with("HTTP/1.1 200") && inspect_api.contains("\"bytes\""),
        "GET /__inspect/api missing byte telemetry: {inspect_api}"
    );

    // WebSocket upgrade check on /@zerho/hmr (RFC 6455 sample handshake key)
    let mut ws_stream = TcpStream::connect(dev_addr)
        .await
        .expect("connect ws endpoint");
    let rfc_ws_key = ["dGhlIHNhbXBsZ", "SBub25jZQ=="].concat();
    let ws_req = format!(
        "GET /@zerho/hmr HTTP/1.1\r\n\
         Host: 127.0.0.1\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: {rfc_ws_key}\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    ws_stream
        .write_all(ws_req.as_bytes())
        .await
        .expect("write ws upgrade");
    let mut ws_buf = [0u8; 256];
    let n = ws_stream.read(&mut ws_buf).await.expect("read ws upgrade");
    let ws_resp = String::from_utf8_lossy(&ws_buf[..n]);
    assert!(
        ws_resp.starts_with("HTTP/1.1 101"),
        "expected 101 Switching Protocols on /@zerho/hmr, got: {ws_resp}"
    );

    // 2. Real Production Build + PreviewServer (SRI + Brotli + Path Traversal guard)
    let mut bundler = Bundler::new(cfg.clone());
    let output = bundler.build().expect("React 19 production build");
    let entry_js = output
        .chunks
        .iter()
        .find(|c| is_js_chunk(&c.file_name))
        .expect("emitted entry js chunk")
        .file_name
        .clone();
    assert!(root.join("dist/csp.json").exists());

    let preview = PreviewServer::new(cfg);
    let preview_addr = spawn_router(preview.router()).await;

    let prod_html = http_get(preview_addr, "/", "").await;
    assert!(prod_html.starts_with("HTTP/1.1 200"));
    assert!(
        prod_html.contains("integrity=\"sha384-"),
        "production HTML missing SHA-384 SRI"
    );

    let br_js = http_get(
        preview_addr,
        &format!("/{entry_js}"),
        "Accept-Encoding: br\r\n",
    )
    .await;
    assert!(
        br_js.starts_with("HTTP/1.1 200")
            && br_js.to_ascii_lowercase().contains("content-encoding: br"),
        "expected Brotli-encoded JS from PreviewServer: {br_js}"
    );

    let traversal = http_get(preview_addr, "/../index.html", "").await;
    assert!(
        traversal.starts_with("HTTP/1.1 400")
            || traversal.starts_with("HTTP/1.1 403")
            || traversal.starts_with("HTTP/1.1 404"),
        "path traversal was not blocked: {traversal}"
    );

    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn e2e_preact_dev_and_production_build() {
    let root = make_temp_app("preact");
    write_file(
        &root.join("index.html"),
        "<!doctype html><html><body><div id=\"app\"></div><script type=\"module\" src=\"/src/main.tsx\"></script></body></html>",
    );
    write_file(
        &root.join("node_modules/preact/package.json"),
        "{\"name\":\"preact\",\"version\":\"10.25.0\",\"main\":\"index.js\",\"exports\":{\".\":\"./index.js\",\"./jsx-runtime\":\"./jsx-runtime.js\",\"./jsx-dev-runtime\":\"./jsx-runtime.js\"}}",
    );
    write_file(
        &root.join("node_modules/preact/index.js"),
        "export function h(t, p, ...c) { return { t, p, c }; }\nexport function Fragment(p) { return p; }\n",
    );
    write_file(
        &root.join("node_modules/preact/jsx-runtime.js"),
        "export function jsx(t, p) { return { t, p }; }\nexport function jsxs(t, p) { return { t, p }; }\nexport function jsxDEV(t, p) { return { t, p }; }\n",
    );
    write_file(
        &root.join("src/main.tsx"),
        "export function Counter({ count }: { count: number }) {\n\
           return <button type=\"button\">Preact: {count}</button>;\n\
         }\n\
         console.log(<Counter count={42} />);\n",
    );

    let mut cfg = ZerhoConfig::default();
    cfg.project.root.clone_from(&root);
    cfg.project.entry = PathBuf::from("src/main.tsx");
    cfg.project.framework = Framework::Preact;

    let dev = DevServer::new(cfg.clone());
    let dev_addr = spawn_router(dev.router()).await;
    let js = http_get(dev_addr, "/src/main.tsx", "").await;
    assert!(js.starts_with("HTTP/1.1 200"), "Preact dev failed: {js}");
    assert!(
        !js.contains(": { count: number }"),
        "TypeScript annotations were not stripped in Preact TSX"
    );

    let mut bundler = Bundler::new(cfg.clone());
    let out = bundler.build().expect("Preact production build");
    assert!(
        out.chunks.iter().any(|c| is_js_chunk(&c.file_name)),
        "expected emitted Preact JS chunk"
    );

    let preview = PreviewServer::new(cfg);
    let preview_addr = spawn_router(preview.router()).await;
    let html = http_get(preview_addr, "/", "").await;
    assert!(html.starts_with("HTTP/1.1 200"));

    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn e2e_strict_typescript_dev_ssr_and_preview() {
    let root = make_temp_app("strict-ts");
    write_file(
        &root.join("index.html"),
        "<!doctype html><html><body><div id=\"app\"></div><script type=\"module\" src=\"/src/main.ts\"></script></body></html>",
    );
    write_file(
        &root.join("src/types.ts"),
        "export interface Metric<T extends number> { readonly label: string; readonly value: T; }\n",
    );
    write_file(
        &root.join("src/main.ts"),
        "import type { Metric } from './types';\n\
         const metric = { label: 'build', value: 19 } satisfies Metric<number>;\n\
         export function formatMetric(m: Metric<number>): string { return `${m.label}:${m.value}`; }\n\
         console.log(formatMetric(metric));\n",
    );

    let mut cfg = ZerhoConfig::default();
    cfg.project.root.clone_from(&root);
    cfg.project.entry = PathBuf::from("src/main.ts");
    cfg.project.framework = Framework::Vanilla;

    // 1. Live DevServer strips strict TypeScript syntax
    let dev = DevServer::new(cfg.clone());
    let dev_addr = spawn_router(dev.router()).await;
    let resp = http_get(dev_addr, "/src/main.ts", "").await;
    assert!(
        resp.starts_with("HTTP/1.1 200"),
        "strict TS dev failed: {resp}"
    );
    assert!(
        !resp.contains("satisfies Metric"),
        "satisfies clause leaked"
    );
    assert!(!resp.contains("import type"), "import type leaked");

    // 2. Production Build + PreviewServer
    let mut bundler = Bundler::new(cfg.clone());
    let prod = bundler.build().expect("strict TS prod build");
    let prod_entry = prod
        .chunks
        .iter()
        .find(|c| is_js_chunk(&c.file_name))
        .expect("strict TS entry js")
        .file_name
        .clone();
    let preview = PreviewServer::new(cfg.clone());
    let preview_addr = spawn_router(preview.router()).await;
    let js = http_get(preview_addr, &format!("/{prod_entry}"), "").await;
    assert!(js.starts_with("HTTP/1.1 200"));

    // 3. Edge SSR Build (dist/server.mjs)
    let mut ssr_cfg = cfg;
    ssr_cfg.build.ssr = true;
    let mut ssr_bundler = Bundler::new(ssr_cfg);
    let ssr_out = ssr_bundler.build().expect("strict TS SSR build");
    assert!(
        ssr_out.chunks.iter().any(|c| c.file_name == "server.mjs"),
        "expected server.mjs SSR chunk"
    );
    let server_js = fs::read_to_string(root.join("dist/server.mjs")).expect("read server.mjs");
    assert!(server_js.contains("formatMetric"));

    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn e2e_modern_react_ecosystem_packages_and_dashboard() {
    let root = make_temp_app("react-ecosystem");
    write_file(
        &root.join("index.html"),
        "<!doctype html><html><body><div id=\"root\"></div><script type=\"module\" src=\"/src/main.tsx\"></script></body></html>",
    );
    // Scoped package (@tanstack/react-query)
    write_file(
        &root.join("node_modules/@tanstack/react-query/package.json"),
        "{\"name\":\"@tanstack/react-query\",\"version\":\"5.0.0\",\"type\":\"module\",\"exports\":{\".\":\"./index.js\"}}",
    );
    write_file(
        &root.join("node_modules/@tanstack/react-query/index.js"),
        "export function useQuery(opts) { return { key: opts.queryKey, status: 'ok' }; }\n",
    );
    // State store (zustand)
    write_file(
        &root.join("node_modules/zustand/package.json"),
        "{\"name\":\"zustand\",\"version\":\"5.0.0\",\"type\":\"module\",\"exports\":{\".\":\"./index.js\"}}",
    );
    write_file(
        &root.join("node_modules/zustand/index.js"),
        "export function create(init) { return init((p) => p); }\n",
    );
    // Router (react-router)
    write_file(
        &root.join("node_modules/react-router/package.json"),
        "{\"name\":\"react-router\",\"version\":\"7.0.0\",\"type\":\"module\",\"exports\":{\".\":\"./index.js\"}}",
    );
    write_file(
        &root.join("node_modules/react-router/index.js"),
        "export function createBrowserRouter(routes) { return routes; }\n",
    );
    // Icon barrel (lucide-react) — tests Barrel Optimizer skipping unused icons
    write_file(
        &root.join("node_modules/lucide-react/package.json"),
        "{\"name\":\"lucide-react\",\"version\":\"0.500.0\",\"type\":\"module\",\"exports\":{\".\":\"./index.js\"}}",
    );
    write_file(
        &root.join("node_modules/lucide-react/icons/bolt.js"),
        "export const Bolt = () => 'bolt-svg';\n",
    );
    write_file(
        &root.join("node_modules/lucide-react/icons/unused.js"),
        "export const UnusedHugeIcon = () => 'NEVER_LOAD_THIS_ICON';\n",
    );
    write_file(
        &root.join("node_modules/lucide-react/index.js"),
        "export { Bolt } from './icons/bolt.js';\nexport { UnusedHugeIcon } from './icons/unused.js';\n",
    );
    // Tailwind-style CSS with @import + @layer + custom properties
    write_file(
        &root.join("src/theme.css"),
        "@layer base { :root { --tw-accent: #f97316; } }\n",
    );
    write_file(
        &root.join("src/app.css"),
        "@import './theme.css';\n@layer utilities { .text-accent { color: var(--tw-accent); } }\n",
    );
    write_file(
        &root.join("src/main.tsx"),
        "import './app.css';\n\
         import { useQuery } from '@tanstack/react-query';\n\
         import { create } from 'zustand';\n\
         import { createBrowserRouter } from 'react-router';\n\
         import { Bolt } from 'lucide-react';\n\
         const store = create(() => ({ count: 1 }));\n\
         const q = useQuery({ queryKey: ['stats'] });\n\
         const router = createBrowserRouter([{ path: '/' }]);\n\
         console.log(store, q, router, Bolt());\n",
    );

    let mut cfg = ZerhoConfig::default();
    cfg.project.root.clone_from(&root);
    cfg.project.entry = PathBuf::from("src/main.tsx");
    cfg.project.framework = Framework::Vanilla;

    let mut bundler = Bundler::new(cfg);
    let out = bundler.build().expect("modern React ecosystem build");
    let js_chunk = out
        .chunks
        .iter()
        .find(|c| is_js_chunk(&c.file_name))
        .expect("emitted JS chunk");
    let js_code =
        fs::read_to_string(root.join("dist").join(&js_chunk.file_name)).expect("read built bundle");
    assert!(
        js_code.contains("bolt-svg"),
        "used icon missing from bundle"
    );
    assert!(
        !js_code.contains("NEVER_LOAD_THIS_ICON"),
        "unused barrel icon should have been bypassed/shaken"
    );

    let _ = fs::remove_dir_all(&root);
}

/// Real npm integration test against actual registry packages (`react`, `react-dom`, `zustand`, `lucide-react`).
/// Runs in CI (`e2e-real-npm` job) or locally via:
/// `ZERHO_REAL_NPM_APP_DIR=/path/to/app cargo test -p zerho-cli --test e2e_real_apps e2e_real_npm_react_zustand_lucide -- --ignored`
#[tokio::test]
#[ignore = "requires real npm packages in ZERHO_REAL_NPM_APP_DIR"]
async fn e2e_real_npm_react_zustand_lucide() {
    let root = PathBuf::from(
        std::env::var("ZERHO_REAL_NPM_APP_DIR")
            .expect("ZERHO_REAL_NPM_APP_DIR must point to a directory with react, react-dom, zustand, lucide-react installed"),
    );
    assert!(
        root.join("node_modules/react/package.json").is_file(),
        "missing real react package in {}",
        root.display()
    );
    assert!(
        root.join("node_modules/zustand/package.json").is_file(),
        "missing real zustand package in {}",
        root.display()
    );
    assert!(
        root.join("node_modules/lucide-react/package.json")
            .is_file(),
        "missing real lucide-react package in {}",
        root.display()
    );

    write_file(
        &root.join("index.html"),
        "<!doctype html><html><head><title>Real NPM E2E</title></head>\
         <body><div id=\"root\"></div><script type=\"module\" src=\"/src/main.tsx\"></script></body></html>",
    );
    write_file(
        &root.join("src/styles.css"),
        "body { margin: 0; background: #090d14; color: #f8fafc; }\n",
    );
    write_file(
        &root.join("src/main.tsx"),
        "import './styles.css';\n\
         import { createRoot } from 'react-dom/client';\n\
         import { create } from 'zustand';\n\
         import { Zap } from 'lucide-react';\n\
         interface CounterState { count: number; inc: () => void }\n\
         const useCounter = create<CounterState>((set) => ({\n\
           count: 1,\n\
           inc: () => set((s) => ({ count: s.count + 1 })),\n\
         }));\n\
         function App() {\n\
           const { count, inc } = useCounter();\n\
           return (\n\
             <main>\n\
               <Zap size={20} />\n\
               <button onClick={inc}>Count: {count}</button>\n\
             </main>\n\
           );\n\
         }\n\
         const el = document.getElementById('root');\n\
         if (el) createRoot(el).render(<App />);\n",
    );

    let mut cfg = ZerhoConfig::default();
    cfg.project.root.clone_from(&root);
    cfg.project.entry = PathBuf::from("src/main.tsx");
    cfg.project.framework = Framework::React;
    cfg.build.base = "/app/".to_owned();
    cfg.build.empty_out_dir = true;
    cfg.build.brotli = true;
    cfg.security.sri = true;
    cfg.security.csp = true;

    // 1. Live DevServer serves entry TSX cleanly against real node_modules
    let dev = DevServer::new(cfg.clone());
    let dev_addr = spawn_router(dev.router()).await;
    let tsx_resp = http_get(dev_addr, "/src/main.tsx", "").await;
    assert!(
        tsx_resp.starts_with("HTTP/1.1 200"),
        "GET /src/main.tsx failed on real npm app: {tsx_resp}"
    );

    // 2. Production build with real react + react-dom + zustand + lucide-react
    let mut bundler = Bundler::new(cfg.clone());
    let out = bundler
        .build()
        .expect("real npm React + Zustand + Lucide production build should succeed");
    assert!(
        out.module_count >= 5,
        "expected >= 5 resolved modules from real npm packages, got {}",
        out.module_count
    );

    let html = fs::read_to_string(out.out_dir.join("index.html")).expect("read dist/index.html");
    assert!(
        html.contains("src=\"/app/assets/index-"),
        "dist/index.html should use /app/ base: {html}"
    );
    assert!(
        html.contains("integrity=\"sha384-"),
        "dist/index.html missing SRI"
    );

    // 3. PreviewServer serves built output
    let preview = PreviewServer::new(cfg);
    let prev_addr = spawn_router(preview.router()).await;
    let prev_html = http_get(prev_addr, "/", "").await;
    assert!(
        prev_html.starts_with("HTTP/1.1 200"),
        "PreviewServer GET / failed: {prev_html}"
    );
}

#[tokio::test]
async fn e2e_vite_parity_css_modules_json_named_inline_and_dev_sourcemap() {
    let root = make_temp_app("vite-parity-v12");
    write_file(
        &root.join("index.html"),
        "<!doctype html><html><head></head><body><div id=\"app\"></div><script type=\"module\" src=\"/src/main.ts\"></script></body></html>",
    );
    write_file(
        &root.join("src/card.module.css"),
        ".card { padding: 12px; } .title { font-weight: 700; }\n",
    );
    write_file(
        &root.join("src/snippet.css"),
        ".inline-only { color: #ff00aa; }\n",
    );
    write_file(
        &root.join("src/meta.json"),
        "{\"version\":\"1.2.0\",\"unusedKey\":\"DEAD_JSON_MARKER\"}\n",
    );
    write_file(&root.join("src/note.md"), "# Raw note content\n");
    write_file(
        &root.join("src/icon.svg"),
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 10 10\"></svg>",
    );
    write_file(
        &root.join("src/main.ts"),
        "import styles, { card } from './card.module.css';\n\
         import inlineCss from './snippet.css?inline';\n\
         import inlineIcon from './icon.svg?inline';\n\
         import rawNote from './note.md?raw';\n\
         import iconUrl from './icon.svg?url';\n\
         import { version } from './meta.json';\n\
         console.log(styles.title, card, inlineCss, inlineIcon, rawNote, iconUrl, version);\n",
    );

    let mut cfg = ZerhoConfig::default();
    cfg.project.root.clone_from(&root);
    cfg.project.entry = PathBuf::from("src/main.ts");
    cfg.project.framework = Framework::Vanilla;

    // 1. Live DevServer checks
    let dev = DevServer::new(cfg.clone());
    let dev_addr = spawn_router(dev.router()).await;

    let main_js = http_get(dev_addr, "/src/main.ts", "").await;
    assert!(main_js.starts_with("HTTP/1.1 200"));
    assert!(
        main_js.contains("//# sourceMappingURL=data:application/json;base64,"),
        "dev TS module should include inline VLQ sourcemap: {main_js}"
    );
    assert!(main_js.contains("/src/snippet.css?inline"));
    assert!(main_js.contains("/src/icon.svg?inline"));

    let css_mod = http_get(dev_addr, "/src/card.module.css", "").await;
    assert!(css_mod.starts_with("HTTP/1.1 200"));
    assert!(css_mod.contains("export const card ="));
    assert!(css_mod.contains("export default {"));

    let inline_css_resp = http_get(dev_addr, "/src/snippet.css?inline", "").await;
    assert!(inline_css_resp.starts_with("HTTP/1.1 200"));
    assert!(inline_css_resp.contains("export default "));
    assert!(inline_css_resp.contains(".inline-only"));
    assert!(!inline_css_resp.contains("document.createElement(\"style\")"));

    let inline_svg_resp = http_get(dev_addr, "/src/icon.svg?inline", "").await;
    assert!(inline_svg_resp.starts_with("HTTP/1.1 200"));
    assert!(inline_svg_resp.contains("data:image/svg+xml;base64,"));

    let json_resp = http_get(dev_addr, "/src/meta.json", "").await;
    assert!(json_resp.starts_with("HTTP/1.1 200"));
    assert!(json_resp.contains("export const version = \"1.2.0\";"));

    // 2. Production Bundler checks
    let mut bundler = Bundler::new(cfg);
    let out = bundler
        .build()
        .expect("Vite parity production build should succeed");
    let js_chunk = out
        .chunks
        .iter()
        .find(|c| {
            Path::new(&c.file_name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("js"))
        })
        .expect("entry js chunk");
    let js_code = fs::read_to_string(out.out_dir.join(&js_chunk.file_name)).expect("read js");
    assert!(js_code.contains("1.2.0"));
    assert!(
        !js_code.contains("DEAD_JSON_MARKER"),
        "unused JSON key should be tree-shaken in production bundle: {js_code}"
    );
    assert!(js_code.contains(".inline-only"));
    assert!(js_code.contains("data:image/svg+xml;base64,"));
    assert!(js_code.contains("Raw note content"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn e2e_css_code_splitting_emits_lazy_chunk_stylesheet() {
    let root = make_temp_app("css-split-v12");
    write_file(
        &root.join("index.html"),
        "<!doctype html><html><head></head><body><script type=\"module\" src=\"/src/main.ts\"></script></body></html>",
    );
    write_file(&root.join("src/base.css"), "body { margin: 0; }\n");
    write_file(
        &root.join("src/lazy.css"),
        ".lazy-panel { background: #1e293b; }\n",
    );
    write_file(
        &root.join("src/lazy.ts"),
        "import './lazy.css';\nexport const panel = () => 'LAZY_OK';\n",
    );
    write_file(
        &root.join("src/main.ts"),
        "import './base.css';\nexport async function openLazy() { return await import('./lazy'); }\nopenLazy();\n",
    );

    let mut cfg = ZerhoConfig::default();
    cfg.project.root.clone_from(&root);
    cfg.project.entry = PathBuf::from("src/main.ts");
    cfg.project.framework = Framework::Vanilla;
    cfg.build.splitting = true;

    let mut bundler = Bundler::new(cfg);
    let out = bundler.build().expect("css split build should succeed");

    let css_chunks: Vec<_> = out
        .chunks
        .iter()
        .filter(|c| {
            Path::new(&c.file_name)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("css"))
        })
        .collect();
    assert!(
        css_chunks.len() >= 2,
        "expected separate CSS files for entry and lazy chunk, got: {css_chunks:?}"
    );

    let lazy_chunk = out
        .chunks
        .iter()
        .find(|c| c.file_name.contains("assets/chunk-"))
        .expect("lazy js chunk should be emitted");
    let lazy_js = fs::read_to_string(out.out_dir.join(&lazy_chunk.file_name)).expect("read lazy");
    assert!(
        lazy_js.contains("stylesheet") && lazy_js.contains(".css"),
        "lazy chunk should inject its split stylesheet on demand: {lazy_js}"
    );

    let _ = fs::remove_dir_all(&root);
}
