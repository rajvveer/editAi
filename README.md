# EditAI API

Rust backend for EditAI image uploads, asynchronous image edits, and saved
projects. It uses Axum and Tokio, keeps provider credentials server-side, and
ships with a deterministic demo provider for credential-free development.

## Run

Install a current Rust toolchain, then start the API:

```powershell
cargo run
```

The server listens on `0.0.0.0:8787` and stores images in `./data` by default.
Both values can be changed through environment variables.

## Configuration

Use `.env.example` as the configuration reference. The application reads the
process environment directly; it does not automatically load `.env` files.

| Variable | Purpose | Default |
| --- | --- | --- |
| `PORT` | HTTP port | `8787` |
| `EDITAI_DATA_DIR` | Upload and result directory | `data` |
| `RUST_LOG` | Tracing filter | `editai_api=info` |
| `OPENAI_API_KEY` | Enables the OpenAI image provider | unset |
| `OPENAI_IMAGE_MODEL` | OpenAI image model | `gpt-image-2` |
| `EDITAI_PROVIDER_URL` | Enables a custom multipart image gateway | unset |
| `EDITAI_PROVIDER_TOKEN` | Optional gateway bearer token | unset |

Provider selection is deterministic: OpenAI is preferred when
`OPENAI_API_KEY` is set, then the custom gateway when `EDITAI_PROVIDER_URL` is
set, otherwise the local demo provider is used.

Never commit a real `.env` file or expose provider keys to a client app.

## API

JSON responses use a stable envelope containing `data`, `error`, and a unique
`request_id`.

| Method | Route | Description |
| --- | --- | --- |
| `GET` | `/health` | Service and active-provider status |
| `GET` | `/v1/credits` | Guest credit summary |
| `POST` | `/v1/uploads` | Upload a JPEG, PNG, or WebP image |
| `POST` | `/v1/edits` | Queue an image edit |
| `GET` | `/v1/edits/{id}` | Poll an edit job |
| `POST` | `/v1/edits/{id}/cancel` | Cancel an unfinished job |
| `GET` | `/v1/projects` | List projects, newest first |
| `POST` | `/v1/projects` | Create a project |
| `DELETE` | `/v1/projects/{id}` | Delete a project |
| `GET` | `/files/{name}` | Read an uploaded or generated image |

Uploads are limited to 20 MB and 12,000 × 12,000 pixels. Edit prompts must be
between 3 and 1,500 characters. Jobs and projects remain in memory for the
lifetime of the process.

The custom gateway must accept multipart fields named `image` and `prompt`,
then return valid JPEG, PNG, or WebP bytes with a successful status.

## Verify

```powershell
cargo fmt --check
cargo clippy -- -D warnings
cargo test
```
