use axum::{
    Router,
    routing::{delete, get, post},
};

use crate::{routes, state::AppState};

pub fn router(state: AppState) -> Router {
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
        .with_state(state)
}
