use axum::{
    Router,
    extract::DefaultBodyLimit,
    http::Method,
    routing::{delete, get, post},
};
use tower_http::{
    cors::{Any, CorsLayer},
    services::ServeDir,
    trace::TraceLayer,
};

use crate::{routes, state::AppState};

pub fn router(state: AppState) -> Router {
    let files = state.data_dir.clone();
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_headers(Any)
        .allow_methods([Method::GET, Method::POST, Method::DELETE]);

    Router::new()
        .route("/health", get(routes::health::health))
        .route("/v1/uploads", post(routes::uploads::upload))
        .route("/v1/edits", post(routes::edits::create))
        .route("/v1/edits/{id}", get(routes::edits::get))
        .route("/v1/edits/{id}/cancel", post(routes::edits::cancel))
        .route(
            "/v1/projects",
            get(routes::projects::list).post(routes::projects::create),
        )
        .route("/v1/projects/{id}", delete(routes::projects::delete))
        .route("/v1/credits", get(routes::health::credits))
        .nest_service("/files", ServeDir::new(files))
        .layer(DefaultBodyLimit::max(20 * 1024 * 1024))
        .layer(cors)
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
