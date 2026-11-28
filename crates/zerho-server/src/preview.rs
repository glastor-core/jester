use axum::Router;
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::net::TcpListener;
use zerho_config::ZerhoConfig;
use zerho_core::{ZerhoError, ZerhoResult};

/// Static production preview server (`zerho preview`) serving `build.out_dir`.
#[derive(Debug)]
pub struct PreviewServer {
    config: ZerhoConfig,
    dist_dir: PathBuf,
}

impl PreviewServer {
    pub fn new(config: ZerhoConfig) -> Self {
        let root = config
            .project
            .root
            .canonicalize()
            .unwrap_or_else(|_| config.project.root.clone());
        let dist = if config.build.out_dir.is_absolute() {
            config.build.out_dir.clone()
        } else {
            root.join(&config.build.out_dir)
        };
        let dist_dir = dist.canonicalize().unwrap_or(dist);
        Self { config, dist_dir }
    }

    /// Builds the Axum router serving built production assets with Brotli negotiation.
    pub fn router(&self) -> Router {
        let dist = Arc::new(self.dist_dir.clone());
        Router::new()
            .route("/", get(serve_preview_index))
            .route("/{*path}", get(serve_preview_asset))
            .with_state(dist)
    }

    pub async fn serve(&self) -> ZerhoResult<()> {
        self.config.validate()?;
        if !self.dist_dir.is_dir() {
            return Err(ZerhoError::Server(format!(
                "build output directory `{}` does not exist (run `zerho build` first)",
                self.dist_dir.display()
            )));
        }

        let addr: SocketAddr = format!("{}:{}", self.config.server.host, self.config.server.port)
            .parse()
            .map_err(|err| ZerhoError::Server(format!("invalid bind address: {err}")))?;

        let listener = TcpListener::bind(addr)
            .await
            .map_err(|err| ZerhoError::Server(format!("failed to bind {addr}: {err}")))?;

        println!(
            "zerho preview server running\n  dist:   {}\n  local:  http://{addr}\n",
            self.dist_dir.display()
        );

        let app = self.router();

        axum::serve(listener, app)
            .with_graceful_shutdown(crate::shutdown_signal())
            .await
            .map_err(|err| ZerhoError::Server(err.to_string()))
    }
}

async fn serve_preview_index(
    headers: axum::http::HeaderMap,
    State(dist): State<Arc<PathBuf>>,
) -> Response {
    let accepts_br = accepts_brotli(&headers);
    serve_static_file(&dist, &dist.join("index.html"), accepts_br).await
}

async fn serve_preview_asset(
    AxumPath(req_path): AxumPath<String>,
    headers: axum::http::HeaderMap,
    State(dist): State<Arc<PathBuf>>,
) -> Response {
    let accepts_br = accepts_brotli(&headers);
    let candidate = dist.join(req_path.trim_start_matches('/'));
    if candidate.is_file() {
        serve_static_file(&dist, &candidate, accepts_br).await
    } else {
        serve_static_file(&dist, &dist.join("index.html"), accepts_br).await
    }
}

pub(crate) fn accepts_brotli(headers: &axum::http::HeaderMap) -> bool {
    headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|enc| enc.split(',').any(|part| part.trim().starts_with("br")))
}

pub(crate) async fn serve_static_file(
    dist_root: &Path,
    target: &Path,
    accepts_br: bool,
) -> Response {
    let Ok(canonical) = target.canonicalize() else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    if !canonical.starts_with(dist_root) {
        return (StatusCode::FORBIDDEN, "forbidden").into_response();
    }
    let content_type = match canonical.extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "map") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        Some("woff2") => "font/woff2",
        Some("wasm") => "application/wasm",
        _ => "application/octet-stream",
    };

    if accepts_br {
        let mut br_os = canonical.as_os_str().to_os_string();
        br_os.push(".br");
        let br_path = PathBuf::from(br_os);
        if br_path.is_file()
            && let Ok(br_bytes) = tokio::fs::read(&br_path).await
        {
            return (
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, HeaderValue::from_static(content_type)),
                    (header::CONTENT_ENCODING, HeaderValue::from_static("br")),
                    (header::VARY, HeaderValue::from_static("Accept-Encoding")),
                ],
                br_bytes,
            )
                .into_response();
        }
    }

    let Ok(bytes) = tokio::fs::read(&canonical).await else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, HeaderValue::from_static(content_type))],
        bytes,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn preview_server_blocks_path_traversal_and_serves_brotli() {
        let dir = std::env::temp_dir().join("zerho-server-security-br-test");
        let dist = dir.join("dist");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dist).expect("create dist");
        std::fs::write(dir.join("secret.txt"), "TOP_SECRET_OUTSIDE_DIST").expect("write secret");
        std::fs::write(dist.join("app.js"), "console.log('plain');").expect("write app.js");
        std::fs::write(dist.join("app.js.br"), b"FAKE_BROTLI_BYTES").expect("write app.js.br");

        let dist_canon = dist.canonicalize().expect("canon dist");

        // 1. Path traversal attempt outside dist_root must be rejected (403 Forbidden).
        let traversal =
            serve_static_file(&dist_canon, &dist_canon.join("../secret.txt"), false).await;
        assert_eq!(traversal.status(), StatusCode::FORBIDDEN);

        // 2. Client accepting Brotli receives pre-compressed .br with Content-Encoding: br.
        let mut br_headers = axum::http::HeaderMap::new();
        br_headers.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("gzip, deflate, br"),
        );
        assert!(accepts_brotli(&br_headers));
        let br_resp = serve_static_file(&dist_canon, &dist_canon.join("app.js"), true).await;
        assert_eq!(br_resp.status(), StatusCode::OK);
        assert_eq!(
            br_resp
                .headers()
                .get(header::CONTENT_ENCODING)
                .and_then(|v| v.to_str().ok()),
            Some("br")
        );
        assert_eq!(
            br_resp
                .headers()
                .get(header::VARY)
                .and_then(|v| v.to_str().ok()),
            Some("Accept-Encoding")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
