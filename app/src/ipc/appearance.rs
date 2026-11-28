//! Appearance of servers and groups (SDD §6.10.1): colour and icon, uploaded images and the
//! `arka-image://` URI scheme that serves them.
//!
//! ## Why a URI scheme and not bytes over IPC
//!
//! Icons appear many times per screen (schematic nodes, cards, chips, tables). Served as
//! `arka-image://localhost/<id>` (`http://arka-image.localhost/<id>` on Windows, built by
//! `convertFileSrc(id, 'arka-image')`), the webview loads them like any `<img>`: decoded off
//! the main thread, lazily, and cached by URL. An id is immutable (images are content
//! addressed and never edited), so the response is `Cache-Control: immutable` with the
//! SHA-256 as `ETag`: each image crosses the IPC boundary once. Bytes over IPC would travel as
//! a JSON array (~4× the PNG) and the UI would have to build and keep `data:` URLs itself.

use arka_application::commands::{SetServerAppearance, SetServerGroupAppearance, UploadImage};
use arka_application::dto::{AppearanceDto, UploadedImageDto};
use arka_application::queries::GetImage;
use base64::Engine;
use tauri::http::{Request, Response, StatusCode, header};
use tauri::{Manager, Runtime, State, UriSchemeContext, UriSchemeResponder};

use super::{AppState, IpcError, backend};

/// Name of the URI scheme of the uploaded images.
pub const IMAGE_SCHEME: &str = "arka-image";

/// `SetServerAppearance`: colour and icon of a server (absent = inherit / default).
#[tauri::command]
#[specta::specta]
pub async fn set_server_appearance(
    state: State<'_, AppState>,
    server_id: String,
    appearance: AppearanceDto,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(SetServerAppearance {
            server_id,
            appearance,
        })
        .await?)
}

/// `SetServerGroupAppearance`: colour and icon of a group (absent = accent / default). Its
/// servers without a colour inherit it.
#[tauri::command]
#[specta::specta]
pub async fn set_server_group_appearance(
    state: State<'_, AppState>,
    group_id: String,
    appearance: AppearanceDto,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(SetServerGroupAppearance {
            group_id,
            appearance,
        })
        .await?)
}

/// `UploadImage`: a PNG, JPEG, WebP or GIF of 5 MB at most, as base64 (no `data:` prefix).
/// The backend normalises it to a 256 × 256 PNG; the id is the same for identical images.
#[tauri::command]
#[specta::specta]
pub async fn upload_image(
    state: State<'_, AppState>,
    data_base64: String,
) -> Result<UploadedImageDto, IpcError> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data_base64.trim())
        .map_err(|e| {
            IpcError::from(arka_application::AppError::Validation(
                arka_domain::DomainError::InvalidValue {
                    field: "image",
                    reason: format!("invalid base64: {e}"),
                },
            ))
        })?;
    Ok(backend(&state)
        .await?
        .dispatch(UploadImage { bytes })
        .await?)
}

/// Handler of the `arka-image://` scheme: `GET /<image id>` → the PNG.
pub fn image_protocol<R: Runtime>(
    ctx: UriSchemeContext<'_, R>,
    request: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let app = ctx.app_handle().clone();
    tauri::async_runtime::spawn(async move {
        let id = image_id(request.uri().path()).to_owned();
        let response = match app.state::<AppState>().backend().await {
            Ok(backend) => match backend.ask(GetImage { image_id: id }).await {
                Ok(image) => Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, image.mime)
                    .header(header::CACHE_CONTROL, "public, max-age=31536000, immutable")
                    .header(header::ETAG, format!("\"{}\"", image.sha256))
                    .header("X-Content-Type-Options", "nosniff")
                    .body(image.bytes),
                Err(e) if e.code() == "not_found" || e.code() == "validation" => {
                    status(StatusCode::NOT_FOUND)
                }
                Err(e) => {
                    tracing::warn!(error = %e, "image not served");
                    status(StatusCode::INTERNAL_SERVER_ERROR)
                }
            },
            Err(_) => status(StatusCode::SERVICE_UNAVAILABLE),
        };
        match response {
            Ok(response) => responder.respond(response),
            Err(e) => tracing::error!(error = %e, "invalid image response"),
        }
    });
}

fn status(code: StatusCode) -> Result<Response<Vec<u8>>, tauri::http::Error> {
    Response::builder().status(code).body(Vec::new())
}

/// The id in the path of an `arka-image` URL (`/<id>`, maybe with a query).
fn image_id(path: &str) -> &str {
    let path = path.trim_start_matches('/');
    path.split(['?', '#', '/']).next().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_the_id_of_the_url() {
        assert_eq!(image_id("/0193f1f2-aaaa"), "0193f1f2-aaaa");
        assert_eq!(image_id("/0193f1f2-aaaa?v=2"), "0193f1f2-aaaa");
        assert_eq!(image_id("0193"), "0193");
        assert_eq!(image_id("/"), "");
    }
}
