use crate::{
    app,
    providers::{DemoProvider, ImageEditProvider},
    state::AppState,
};
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use serde_json::{Value, json};
use std::{io::Cursor, sync::Arc, time::Duration};
use tower::ServiceExt;
use uuid::Uuid;

async fn request(
    app: &Router,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    let body = body
        .map(|body| {
            request = std::mem::take(&mut request).header("content-type", "application/json");
            Body::from(body.to_string())
        })
        .unwrap_or_else(Body::empty);
    let response = app
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 25 * 1024 * 1024)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}
async fn session(app: &Router) -> String {
    let (status, body) = request(app, "POST", "/v1/sessions", None, None).await;
    assert_eq!(status, StatusCode::CREATED);
    body["data"]["token"].as_str().unwrap().to_owned()
}
async fn upload(app: &Router, token: &str) -> String {
    let mut png = Cursor::new(Vec::new());
    image::RgbImage::from_pixel(8, 8, image::Rgb([180, 60, 35]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let mut body = b"--test-boundary\r\nContent-Disposition: form-data; name=\"image\"; filename=\"photo.png\"\r\nContent-Type: image/png\r\n\r\n".to_vec();
    body.extend_from_slice(png.get_ref());
    body.extend_from_slice(b"\r\n--test-boundary--\r\n");
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/uploads")
                .header("authorization", format!("Bearer {token}"))
                .header(
                    "content-type",
                    "multipart/form-data; boundary=test-boundary",
                )
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let body: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 10000).await.unwrap()).unwrap();
    body["data"]["file_url"].as_str().unwrap().to_owned()
}
async fn setup(provider: Arc<dyn ImageEditProvider>) -> (AppState, Router) {
    let path = std::env::temp_dir().join(format!("editai-test-{}", Uuid::new_v4()));
    let state = AppState::with_provider(path, provider).await.unwrap();
    let app = app::router(state.clone());
    (state, app)
}
async fn completed(app: &Router, token: &str, id: &str) -> Value {
    for _ in 0..100 {
        let (_, body) = request(app, "GET", &format!("/v1/edits/{id}"), Some(token), None).await;
        if body["data"]["status"] == "completed" {
            return body["data"].clone();
        }
        assert_ne!(body["data"]["status"], "failed", "{body}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("edit did not complete");
}

#[tokio::test]
async fn complete_flow_is_private_and_survives_restart() {
    let (state, app) = setup(Arc::new(DemoProvider)).await;
    let alice = session(&app).await;
    let bob = session(&app).await;
    assert_eq!(
        request(&app, "GET", "/v1/projects", None, None).await.0,
        StatusCode::UNAUTHORIZED
    );
    let source = upload(&app, &alice).await;
    assert_eq!(
        request(&app, "GET", &source, None, None).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        request(&app, "GET", &source, Some(&bob), None).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        request(&app, "GET", &source, Some(&alice), None).await.0,
        StatusCode::OK
    );
    assert_eq!(
        request(&app, "GET", "/files/editai.sqlite3", Some(&alice), None)
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        request(
            &app,
            "POST",
            "/v1/edits",
            Some(&bob),
            Some(json!({"source_url":source,"prompt":"make monochrome"}))
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let (status, body) = request(
        &app,
        "POST",
        "/v1/edits",
        Some(&alice),
        Some(json!({"source_url":source,"prompt":"make monochrome"})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let id = body["data"]["id"].as_str().unwrap();
    assert_eq!(
        request(&app, "GET", &format!("/v1/edits/{id}"), Some(&bob), None)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        request(
            &app,
            "POST",
            &format!("/v1/edits/{id}/cancel"),
            Some(&bob),
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let job = completed(&app, &alice, id).await;
    let (status, project) = request(
        &app,
        "POST",
        "/v1/projects",
        Some(&alice),
        Some(json!({"title":"Portrait", "preview_url":job["result_url"]})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let project_id = project["data"]["id"].as_str().unwrap();
    assert_eq!(
        request(
            &app,
            "DELETE",
            &format!("/v1/projects/{project_id}"),
            Some(&bob),
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        request(&app, "GET", "/v1/projects", Some(&bob), None)
            .await
            .1["data"],
        json!([])
    );
    assert_eq!(
        request(&app, "GET", "/v1/credits", Some(&alice), None)
            .await
            .1["data"]["remaining"],
        11
    );
    let restarted = AppState::with_provider(state.data_dir.clone(), Arc::new(DemoProvider))
        .await
        .unwrap();
    let reopened = app::router(restarted.clone());
    assert_eq!(
        request(&reopened, "GET", "/v1/projects", Some(&alice), None)
            .await
            .1["data"][0]["title"],
        "Portrait"
    );
    assert_eq!(
        request(
            &reopened,
            "GET",
            &format!("/v1/edits/{id}"),
            Some(&alice),
            None
        )
        .await
        .1["data"]["status"],
        "completed"
    );
    assert_eq!(
        request(&reopened, "DELETE", "/v1/data", Some(&alice), None)
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        request(&reopened, "GET", &source, Some(&alice), None)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        request(&reopened, "GET", "/v1/credits", Some(&alice), None)
            .await
            .1["data"]["remaining"],
        11
    );
    assert_eq!(
        request(&reopened, "DELETE", "/v1/session", Some(&alice), None)
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        request(&reopened, "GET", "/v1/projects", Some(&alice), None)
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
}

struct DelayedFailure {
    started: tokio::sync::Notify,
    finish: tokio::sync::Notify,
}

#[derive(Default)]
struct WholeImageChange {
    options: std::sync::Mutex<Vec<crate::models::EditOptions>>,
    input_sizes: std::sync::Mutex<Vec<(u32, u32)>>,
}
#[async_trait::async_trait]
impl ImageEditProvider for WholeImageChange {
    fn name(&self) -> &'static str {
        "webhook"
    }
    async fn edit(
        &self,
        _source: &std::path::Path,
        _reference: Option<&std::path::Path>,
        _prompt: &str,
        options: &crate::models::EditOptions,
        output: &std::path::Path,
    ) -> anyhow::Result<()> {
        self.options.lock().unwrap().push(options.clone());
        let image = image::open(_source)?;
        self.input_sizes
            .lock()
            .unwrap()
            .push((image.width(), image.height()));
        image::RgbImage::from_pixel(2, 2, image::Rgb([10, 240, 200])).save(output)?;
        Ok(())
    }
}

#[tokio::test]
async fn edit_options_reach_provider_and_region_protection_is_enforced_after_generation() {
    let provider = Arc::new(WholeImageChange::default());
    let (state, app) = setup(provider.clone()).await;
    let token = session(&app).await;
    let source = upload(&app, &token).await;
    for options in [
        json!({"seed":2147483648_u64}),
        json!({"region":{"left":0.8,"top":0.0,"right":0.2,"bottom":1.0}}),
    ] {
        assert_eq!(
            request(
                &app,
                "POST",
                "/v1/edits",
                Some(&token),
                Some(json!({
                    "source_url":source, "prompt":"replace the jacket", "options":options,
                }))
            )
            .await
            .0,
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        request(&app, "GET", "/v1/credits", Some(&token), None)
            .await
            .1["data"]["remaining"],
        12
    );
    let options = json!({"quality":"quick","seed":0,"preserve_identity":true,
        "region":{"left":0.0,"top":0.0,"right":0.5,"bottom":0.5}});
    let (status, accepted) = request(
        &app,
        "POST",
        "/v1/edits",
        Some(&token),
        Some(json!({
            "source_url":source,"prompt":"replace the jacket","options":options,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let job = completed(&app, &token, accepted["data"]["id"].as_str().unwrap()).await;
    assert_eq!(job["options"], options);
    let mut provider_options = options.clone();
    provider_options["region"] = Value::Null;
    provider_options["preserve_identity"] = json!(false);
    assert_eq!(
        serde_json::to_value(&provider.options.lock().unwrap()[0]).unwrap(),
        provider_options
    );
    assert_eq!(provider.input_sizes.lock().unwrap()[0], (6, 6));
    let result = image::open(
        state
            .media_dir
            .join(crate::storage::safe_file_name(job["result_url"].as_str().unwrap()).unwrap()),
    )
    .unwrap()
    .to_rgb8();
    assert_eq!(result.dimensions(), (8, 8));
    for (x, y, pixel) in result.enumerate_pixels() {
        assert_eq!(
            *pixel,
            if x < 4 && y < 4 {
                image::Rgb([10, 240, 200])
            } else {
                image::Rgb([180, 60, 35])
            }
        );
    }
    let (_, randomized) = request(
        &app,
        "POST",
        "/v1/edits",
        Some(&token),
        Some(json!({
            "source_url":source,"prompt":"make the jacket green",
        })),
    )
    .await;
    let seed = randomized["data"]["options"]["seed"].as_u64().unwrap();
    assert!(seed <= i32::MAX as u64);
    assert_eq!(randomized["data"]["options"]["quality"], "detail");
    let job = completed(&app, &token, randomized["data"]["id"].as_str().unwrap()).await;
    assert_eq!(job["options"]["seed"], seed);
}
#[async_trait::async_trait]
impl ImageEditProvider for DelayedFailure {
    fn name(&self) -> &'static str {
        "test"
    }
    async fn edit(
        &self,
        _source: &std::path::Path,
        _reference: Option<&std::path::Path>,
        _prompt: &str,
        _options: &crate::models::EditOptions,
        _output: &std::path::Path,
    ) -> anyhow::Result<()> {
        self.started.notify_one();
        self.finish.notified().await;
        anyhow::bail!("provider failure after cancellation")
    }
}
#[tokio::test]
async fn cancellation_cannot_be_overwritten_by_a_provider_failure_or_bypass_quota() {
    let provider = Arc::new(DelayedFailure {
        started: tokio::sync::Notify::new(),
        finish: tokio::sync::Notify::new(),
    });
    let (mut state, _) = setup(provider.clone()).await;
    state.daily_limit = 1;
    state.global_daily_limit = 1;
    let app = app::router(state.clone());
    let token = session(&app).await;
    let source = upload(&app, &token).await;
    let (_, body) = request(
        &app,
        "POST",
        "/v1/edits",
        Some(&token),
        Some(json!({"source_url":source,"prompt":"change the light",
            "options":{"region":{"left":0.0,"top":0.0,"right":0.5,"bottom":0.5}}})),
    )
    .await;
    let id = body["data"]["id"].as_str().unwrap();
    tokio::time::timeout(Duration::from_secs(2), provider.started.notified())
        .await
        .unwrap();
    let context = state.media_dir.join(format!("{id}-context.png"));
    assert!(context.exists());
    assert_eq!(
        request(
            &app,
            "POST",
            &format!("/v1/edits/{id}/cancel"),
            Some(&token),
            None
        )
        .await
        .1["data"]["status"],
        "cancelled"
    );
    provider.finish.notify_one();
    for _ in 0..100 {
        if state.queue.available_permits() == 20 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(state.queue.available_permits(), 20);
    assert!(
        !context.exists(),
        "Cancelled/failed provider left its private context patch behind"
    );
    assert_eq!(
        request(&app, "GET", &format!("/v1/edits/{id}"), Some(&token), None)
            .await
            .1["data"]["status"],
        "cancelled"
    );
    assert_eq!(
        request(
            &app,
            "POST",
            "/v1/edits",
            Some(&token),
            Some(json!({"source_url":source,"prompt":"try again"}))
        )
        .await
        .1["error"]["code"],
        "DAILY_LIMIT"
    );
    assert_eq!(
        request(&app, "DELETE", "/v1/session", Some(&token), None)
            .await
            .0,
        StatusCode::OK
    );
    let other = session(&app).await;
    let source = upload(&app, &other).await;
    assert_eq!(
        request(
            &app,
            "POST",
            "/v1/edits",
            Some(&other),
            Some(json!({"source_url":source,"prompt":"try again"}))
        )
        .await
        .1["error"]["code"],
        "SERVICE_DAILY_LIMIT"
    );
}

#[tokio::test]
async fn retention_preserves_saved_projects_and_expires_unneeded_images() {
    let (state, app) = setup(Arc::new(DemoProvider)).await;
    let token = session(&app).await;
    let saved = upload(&app, &token).await;
    let discarded = upload(&app, &token).await;
    request(
        &app,
        "POST",
        "/v1/projects",
        Some(&token),
        Some(json!({"preview_url":saved})),
    )
    .await;
    state
        .database()
        .unwrap()
        .execute("UPDATE files SET created_at=1", [])
        .unwrap();
    state.cleanup().await.unwrap();
    assert_eq!(
        request(&app, "GET", &saved, Some(&token), None).await.0,
        StatusCode::OK
    );
    assert_eq!(
        request(&app, "GET", &discarded, Some(&token), None).await.0,
        StatusCode::NOT_FOUND
    );
}

struct DelayedBody {
    started: Option<tokio::sync::oneshot::Sender<()>>,
    release: tokio::sync::oneshot::Receiver<Vec<u8>>,
    done: bool,
}
impl http_body::Body for DelayedBody {
    type Data = axum::body::Bytes;
    type Error = std::convert::Infallible;
    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<http_body::Frame<Self::Data>, Self::Error>>> {
        use std::{future::Future, task::Poll};
        if self.done {
            return Poll::Ready(None);
        }
        if let Some(started) = self.started.take() {
            let _ = started.send(());
        }
        match std::pin::Pin::new(&mut self.release).poll(cx) {
            Poll::Ready(Ok(bytes)) => {
                self.done = true;
                Poll::Ready(Some(Ok(http_body::Frame::data(bytes.into()))))
            }
            Poll::Ready(Err(_)) => {
                self.done = true;
                Poll::Ready(None)
            }
            Poll::Pending => Poll::Pending,
        }
    }
}
fn stalled_upload(
    app: Router,
    token: &str,
) -> (
    tokio::sync::oneshot::Receiver<()>,
    tokio::sync::oneshot::Sender<Vec<u8>>,
    tokio::task::JoinHandle<axum::response::Response>,
) {
    let (started, started_rx) = tokio::sync::oneshot::channel();
    let (release, release_rx) = tokio::sync::oneshot::channel();
    let body = Body::new(DelayedBody {
        started: Some(started),
        release: release_rx,
        done: false,
    });
    let request = Request::builder()
        .method("POST")
        .uri("/v1/uploads")
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "multipart/form-data; boundary=late")
        .body(body)
        .unwrap();
    let handle = tokio::spawn(async move { app.oneshot(request).await.unwrap() });
    (started_rx, release, handle)
}

#[tokio::test]
async fn clearing_data_cannot_be_undone_by_an_upload_already_in_flight() {
    let (state, app) = setup(Arc::new(DemoProvider)).await;
    let token = session(&app).await;
    let (started, release, handle) = stalled_upload(app.clone(), &token);
    started.await.unwrap();
    assert_eq!(
        request(&app, "DELETE", "/v1/data", Some(&token), None)
            .await
            .0,
        StatusCode::OK
    );
    let mut png = Cursor::new(Vec::new());
    image::RgbImage::new(2, 2)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let mut body = b"--late\r\nContent-Disposition: form-data; name=\"image\"; filename=\"late.png\"\r\nContent-Type: image/png\r\n\r\n".to_vec();
    body.extend_from_slice(png.get_ref());
    body.extend_from_slice(b"\r\n--late--\r\n");
    release.send(body).unwrap();
    let response = handle.await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 10000).await.unwrap()).unwrap();
    assert_eq!(body["error"]["code"], "DATA_CLEARED");
    assert_eq!(
        state
            .database()
            .unwrap()
            .query_row("SELECT count(*) FROM files", [], |row| row.get::<_, u64>(0))
            .unwrap(),
        0
    );
    assert_eq!(std::fs::read_dir(&state.media_dir).unwrap().count(), 0);
    assert_eq!(
        request(&app, "GET", "/v1/credits", Some(&token), None)
            .await
            .0,
        StatusCode::OK
    );
}

#[tokio::test(start_paused = true)]
async fn a_stalled_upload_times_out_and_releases_its_slot() {
    let (state, app) = setup(Arc::new(DemoProvider)).await;
    let token = session(&app).await;
    let (started, _release, handle) = stalled_upload(app, &token);
    started.await.unwrap();
    assert_eq!(state.uploads.available_permits(), 1);
    tokio::time::advance(Duration::from_secs(61)).await;
    let response = handle.await.unwrap();
    let body: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 10000).await.unwrap()).unwrap();
    assert_eq!(body["error"]["code"], "UPLOAD_TIMEOUT");
    assert_eq!(state.uploads.available_permits(), 2);
}
