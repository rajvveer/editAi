use crate::{error::ApiError, routes, state::AppState, storage};
use axum::{
    Router,
    extract::DefaultBodyLimit,
    http::{HeaderValue, Method, header},
    middleware,
    routing::{delete, get, post},
};
use tower_http::{cors::CorsLayer, trace::TraceLayer};

pub fn router(state: AppState) -> Router {
    let origins: Vec<HeaderValue> = std::env::var("EDITAI_CORS_ORIGINS")
        .unwrap_or_default()
        .split(',')
        .filter_map(|value| value.trim().parse().ok())
        .collect();
    let cors = CorsLayer::new()
        .allow_origin(origins)
        .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE])
        .allow_methods([Method::GET, Method::POST, Method::DELETE]);
    let private = Router::new()
        .route(
            "/v1/uploads",
            post(routes::uploads::upload).layer(DefaultBodyLimit::max(21 * 1024 * 1024)),
        )
        .route("/v1/edits", post(routes::edits::create))
        .route("/v1/edits/{id}", get(routes::edits::get))
        .route("/v1/edits/{id}/cancel", post(routes::edits::cancel))
        .route(
            "/v1/projects",
            get(routes::projects::list).post(routes::projects::create),
        )
        .route("/v1/projects/{id}", delete(routes::projects::delete))
        .route("/v1/credits", get(routes::health::credits))
        .route("/v1/session", delete(routes::sessions::delete))
        .route("/v1/data", delete(routes::sessions::clear_data))
        .route("/files/{name}", get(storage::download))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            routes::sessions::authenticate,
        ));
    Router::new()
        .merge(private)
        .route("/health", get(routes::health::health))
        .route("/ready", get(routes::health::ready))
        .route("/v1/sessions", post(routes::sessions::create))
        .fallback(|| async { ApiError::not_found("That endpoint does not exist.") })
        .layer(DefaultBodyLimit::max(16 * 1024))
        .layer(middleware::from_fn(crate::error::response_headers))
        .layer(cors)
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
