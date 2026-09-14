# EditAI API

Axum/Tokio image editing API with private device sessions, SQLite persistence,
a bounded job queue, and a free daily allowance. There are no payments or
subscriptions. The local demo provider applies deterministic image adjustments;
real prompt editing requires OpenAI or a private model gateway.

## Run

```powershell
cargo run
```

The process reads environment variables directly; it does not auto-load `.env`.
See [`.env.example`](.env.example). Default address is `0.0.0.0:8787`.
Keep provider secrets on the server and use HTTPS for all public client traffic.

| Variable | Default | Meaning |
| --- | --- | --- |
| `PORT` | `8787` | Listening port |
| `EDITAI_DATA_DIR` | `data` | Private images, SQLite database, and process lock |
| `OPENAI_API_KEY` | unset | Select the OpenAI provider |
| `OPENAI_IMAGE_MODEL` | `gpt-image-2` | Configurable image editing model |
| `EDITAI_PROVIDER_URL` | unset | Multipart gateway edit endpoint |
| `EDITAI_PROVIDER_HEALTH_URL` | unset | Optional gateway health endpoint checked by `/ready` |
| `EDITAI_PROVIDER_TOKEN` | unset | Gateway bearer token |
| `EDITAI_REQUIRE_PROVIDER` | `false` | Refuse startup in demo mode when `true` |
| `EDITAI_DAILY_LIMIT` | `12` | Accepted edits per device per UTC day |
| `EDITAI_GLOBAL_DAILY_LIMIT` | `200` | Accepted edits across all devices per UTC day |
| `EDITAI_MAX_CONCURRENT_JOBS` | `1` | Simultaneous provider operations |
| `EDITAI_MAX_PENDING_JOBS` | `20` | Total accepted running and waiting jobs |
| `EDITAI_MAX_STORAGE_MB` | `10240` | Maximum tracked image storage |
| `EDITAI_RETENTION_DAYS` | `7` | Unsaved server image retention |
| `EDITAI_CORS_ORIGINS` | unset | Comma-separated exact browser origins |
| `RUST_LOG` | `editai_api=info` | Log filter |

Provider priority is OpenAI, then the configured gateway, then demo. Blank
provider variables are ignored. `/health` is a liveness endpoint; `/ready`
checks the database and, when configured, the gateway health endpoint. Without
`EDITAI_PROVIDER_HEALTH_URL`, readiness confirms configuration rather than
external provider connectivity or valid hosted credentials.

## Device authentication and API

`POST /v1/sessions` creates a guest session and returns
`{ "data": { "token": "...", "user_id": "...", "remaining": 12, "limit": 12 } }`.
Store the token securely on the device. Send `Authorization: Bearer <token>`
for every private endpoint, including image downloads. Tokens contain two random
UUIDs; the database stores SHA-256 token hashes. There is no password, fabricated
social login, or recovery mechanism. Losing the device token loses online access
to its private library; locally downloaded images remain on that device.

JSON responses use `{ "data": ..., "error": null, "request_id": "..." }`.
Failures include an `error` with `code` and a user-safe `message`. Images return
PNG bytes with `Cache-Control: private, no-store`. Owner checks return `404` for
other devices' resources. The storage directory and database are never served
as a static directory.

| Method | Route | Access / behavior |
| --- | --- | --- |
| `GET` | `/health` | Public liveness, provider, reference capability |
| `GET` | `/ready` | Public readiness, returns `503` when a configured probe fails |
| `POST` | `/v1/sessions` | Public new device session; at most 500 issued per UTC day |
| `GET` | `/v1/credits` | Actual `remaining`, `limit`, `plan: free`, `resets_at` |
| `POST` | `/v1/uploads` | Multipart `image` field containing one image |
| `POST` | `/v1/edits` | `source_url`, `prompt`, optional `reference_url` and `options` |
| `GET` | `/v1/edits/{id}` | Poll a private job |
| `POST` | `/v1/edits/{id}/cancel` | Durable, idempotent cancellation |
| `GET` | `/v1/projects` | Own saved projects, newest first |
| `POST` | `/v1/projects` | `preview_url`, optional title; same-image save is idempotent |
| `DELETE` | `/v1/projects/{id}` | Remove a saved project |
| `DELETE` | `/v1/data` | Delete own server images, jobs, projects; keep session and daily usage |
| `DELETE` | `/v1/session` | Delete own data and revoke token |
| `GET` | `/files/{name}` | Authenticated owner-only PNG download |

Upload limits: 20 MB, 24 megapixels, and 12,000 pixels per dimension. Image
signatures and decoded contents are checked, and successful uploads are
re-encoded to PNG to remove metadata after applying camera EXIF orientation.
Private downloads stream through bounded buffers and support HTTP range requests. Multipart requests allow 21 MB including
framing and a 60-second body-read deadline; JSON requests allow 16 KB. Prompts contain 3–1500 Unicode characters;
titles contain 1–100 characters. Limits include 200 stored images and two active
jobs per device, 500 saved projects, two simultaneous upload decoders, the global
storage cap, and the bounded provider queue. Images must belong to the same
device as the job or saved project.

The gateway accepts `image`, `prompt`, optional `reference_image`, and an `options`
JSON string as multipart fields, and returns raw JPEG/PNG/WebP bytes. Outputs are bounded and validated
before publishing them privately. OpenAI receives the source and optional
reference as `image[]` parts. Demo mode rejects references with
`REFERENCE_UNSUPPORTED` instead of pretending to apply them.

Edit options are optional and persisted in the returned job:

```json
{
  "quality": "detail",
  "seed": 12345,
  "preserve_identity": true,
  "region": {"left": 0.2, "top": 0.25, "right": 0.8, "bottom": 0.75}
}
```

`quality` is `quick`, `standard`, or `detail` (default). The local gateway caps
the long image edge at 512, 768, or 1024 pixels respectively, further bounded by
`FLUX_MAX_EDGE`. Small inputs use a minimum 512-pixel inference canvas (within
the configured cap), then return to their actual source size. OpenAI
maps these modes to low, medium, and high quality. `preserve_identity` defaults
to true and adds an identity-preservation instruction; identity inside a generated
region is a model best effort. Style requests remain free to change the medium.
Partial region crops use the shared composition-preservation instruction instead
of face-specific wording, which can invent a face when only a shoulder is visible.
The user's setting remains in job history and still guides whole-image edits.

`region` is an optional rectangle in source-image coordinates normalized to 0-1.
Left/top must precede right/bottom. The backend sends a local context crop to the
provider, padded by 35% of the selection size or at least 4% of the source size.
The model edits that actual crop rather than relying on numeric rectangle prompts.
The backend maps the resulting patch back to its original position and copies
only pixels inside the rectangle; all pixels outside
remain exactly from the source, including alpha and 16-bit precision. Edges round
outward to whole pixels. A soft border blends inward by up to eight pixels (at
most 5% of the smaller selected dimension), without touching any outside pixel.
Private context crops are deleted after success, cancellation, or failure.
This is a rectangular selection, not automatic subject
segmentation; select a tight region and check the boundary before exporting.
Omit the region for a whole-image edit.

`seed` is an optional integer from 0 to 2147483647. The local gateway uses a fresh
per-request random generator. When omitted, the API generates and stores a seed
for gateway jobs so retrying the same source, prompt, options, and model can reuse
it. Reproduction is tied to the same runtime/hardware, not promised across model
or dependency changes. OpenAI and demo reject explicit seeds with
`SEED_UNSUPPORTED`. A custom gateway must implement the options contract to
support the advertised quality/seed controls. `/health` and `/ready` expose
`edit_region`, `quality_modes`, `seed`, `preserve_identity`, and
`transparent_background` capabilities. The current UI's clean backdrop is a solid
background; local FLUX outputs RGB and does not produce transparent cutouts.

The Klein checkpoint remains at the [official four inference steps and guidance
1.0](https://huggingface.co/black-forest-labs/FLUX.2-klein-4B); increasing steps on
this distilled model is not a quality setting. Inputs are explicitly resized to
the latent grid before inference and the original aspect ratio restored afterward,
avoiding Diffusers' implicit crop of unaligned edges. Prompts assign source and
reference roles following [BFL's editing guidance](https://docs.bfl.ai/guides/prompting_editing_multi_reference).
The existing OpenAI integration uses [documented quality values](https://developers.openai.com/api/docs/guides/image-generation)
and leaves `input_fidelity` unset for GPT Image 2, which always uses high fidelity.

## Persistence, cancellation and operations

Sessions, ownership, projects, jobs, and quotas persist in `editai.sqlite3` with
SQLite WAL. Use a persistent data volume and exactly one API process per data
directory; an OS file lock rejects a second instance. Horizontal replicas need
a shared database, object storage, and a shared job worker design before launch.
Back up the whole volume with the API stopped (or use SQLite's online backup API
and a consistent image backup); copying only a live SQLite main file loses WAL
transactions. Legacy images from the old unauthenticated app are left on disk,
remain inaccessible through the new API, and are not assigned to arbitrary new
users. Move or delete those legacy files manually after backing them up.

After a restart, interrupted jobs become `failed` and can be retried explicitly;
completed jobs and saved projects survive. Every accepted edit consumes daily
allowance, including a later cancellation, timeout, or provider failure. Clearing
data preserves daily usage, and issuing new sessions cannot reset the global
provider limit. A `429` reports quota, queue, session, or storage limits.
Cancellation immediately marks the job cancelled. An in-flight provider may
continue until it returns or times out; its worker slot stays occupied and its
output is discarded. This avoids letting repeated cancellations bypass GPU
concurrency limits. Backend provider operations time out within nine minutes.

Retention runs on startup and hourly, processing up to 1000 old images per pass.
Unsaved images expire after the configured number of days; saved project preview
images and active-job inputs/references are retained. Jobs expire after 30 days,
usage history after 90 days. Explicit online-data deletion removes saved images
as well. Data clearing increments a persisted session generation so earlier
uploads or edits cannot recreate deleted data. New files live in the managed
`images/` subdirectory; untracked files abandoned by a crash expire there after
one hour. Existing database-owned images migrate there automatically, while
unowned legacy files outside it remain untouched. Run retention with the same persistent volume. Monitor storage usage,
failed provider calls, and free daily capacity. Do not expose the GPU gateway or
the data directory publicly. Put a TLS reverse proxy with connection/request
limits and abuse protection in front of the API; anonymous device sessions are
not an identity or bot-verification system. Public load testing, provider account
access, backups, and deployment monitoring still require a real environment.

## Verification

```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

Tests exercise owner isolation across uploads/downloads/jobs/projects, complete
editing, restart persistence, actual quotas, deletion, cancellation racing a
provider failure, saved-image retention, camera orientation, uploads racing data deletion,
stalled upload deadlines, and decode/path boundaries. Hosted
provider credentials are not needed for this suite.
