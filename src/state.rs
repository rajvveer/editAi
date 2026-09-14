use std::{
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
};

use anyhow::{Context, Result, bail};
use rusqlite::Connection;
use tokio::{fs, sync::Semaphore};

use crate::{
    error::ApiError,
    providers::{DemoProvider, ImageEditProvider, OpenAiProvider, WebhookProvider},
};

#[derive(Clone)]
pub struct AppState {
    // ponytail: one SQLite writer and one API process; use a server database for multiple API replicas.
    pub db: Arc<Mutex<Connection>>,
    pub data_dir: PathBuf,
    pub media_dir: PathBuf,
    pub provider: Arc<dyn ImageEditProvider>,
    pub workers: Arc<Semaphore>,
    pub queue: Arc<Semaphore>,
    pub uploads: Arc<Semaphore>,
    pub daily_limit: u64,
    pub global_daily_limit: u64,
    pub max_storage_bytes: u64,
    pub retention_days: u64,
    instance_lock: Option<Arc<std::fs::File>>,
}

fn number(name: &str, default: u64, maximum: u64) -> Result<u64> {
    match std::env::var(name) {
        Ok(value) => {
            let value: u64 = value
                .parse()
                .with_context(|| format!("{name} must be a positive integer"))?;
            if value == 0 || value > maximum {
                bail!("{name} must be between 1 and {maximum}");
            }
            Ok(value)
        }
        Err(_) => Ok(default),
    }
}

impl AppState {
    pub async fn new(data_dir: PathBuf) -> Result<Self> {
        let provider: Arc<dyn ImageEditProvider> = if let Some(key) =
            std::env::var("OPENAI_API_KEY")
                .ok()
                .filter(|key| !key.trim().is_empty())
        {
            Arc::new(OpenAiProvider::new(
                key,
                std::env::var("OPENAI_IMAGE_MODEL").unwrap_or_else(|_| "gpt-image-2".into()),
            ))
        } else if let Some(url) = std::env::var("EDITAI_PROVIDER_URL")
            .ok()
            .filter(|url| !url.trim().is_empty())
        {
            let parsed = reqwest::Url::parse(&url).context("invalid EDITAI_PROVIDER_URL")?;
            if !["http", "https"].contains(&parsed.scheme()) {
                bail!("EDITAI_PROVIDER_URL must use HTTP or HTTPS");
            }
            Arc::new(WebhookProvider::new(
                url,
                std::env::var("EDITAI_PROVIDER_TOKEN").ok(),
            ))
        } else {
            Arc::new(DemoProvider)
        };
        match std::env::var("EDITAI_REQUIRE_PROVIDER").as_deref() {
            Ok("true" | "1") if provider.name() == "demo" => bail!(
                "EDITAI_REQUIRE_PROVIDER is enabled; configure OPENAI_API_KEY or EDITAI_PROVIDER_URL"
            ),
            Ok("true" | "1" | "false" | "0") | Err(_) => {}
            Ok(_) => bail!("EDITAI_REQUIRE_PROVIDER must be true, false, 1 or 0"),
        }
        fs::create_dir_all(&data_dir)
            .await
            .context("create data directory")?;
        let instance_lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(data_dir.join(".editai.lock"))
            .context("open instance lock")?;
        instance_lock.try_lock().context(
            "another EditAI API is using this data directory; run one instance per SQLite database",
        )?;
        let mut state = Self::with_provider(data_dir, provider).await?;
        state.instance_lock = Some(Arc::new(instance_lock));
        state.daily_limit = number("EDITAI_DAILY_LIMIT", 12, 10_000)?;
        state.global_daily_limit = number("EDITAI_GLOBAL_DAILY_LIMIT", 200, 1_000_000)?;
        state.max_storage_bytes = number("EDITAI_MAX_STORAGE_MB", 10_240, 1_000_000)? * 1024 * 1024;
        state.workers = Arc::new(Semaphore::new(
            number("EDITAI_MAX_CONCURRENT_JOBS", 1, 32)? as usize
        ));
        state.queue = Arc::new(Semaphore::new(
            number("EDITAI_MAX_PENDING_JOBS", 20, 200)? as usize
        ));
        state.retention_days = number("EDITAI_RETENTION_DAYS", 7, 365)?;
        state.cleanup().await?;
        Ok(state)
    }

    pub async fn with_provider(
        data_dir: PathBuf,
        provider: Arc<dyn ImageEditProvider>,
    ) -> Result<Self> {
        fs::create_dir_all(&data_dir)
            .await
            .context("create data directory")?;
        let media_dir = data_dir.join("images");
        fs::create_dir_all(&media_dir)
            .await
            .context("create private image directory")?;
        let db =
            Connection::open(data_dir.join("editai.sqlite3")).context("open metadata database")?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;
            CREATE TABLE IF NOT EXISTS sessions (id TEXT PRIMARY KEY, token_hash TEXT NOT NULL UNIQUE, created_at INTEGER NOT NULL, generation INTEGER NOT NULL DEFAULT 0);
            CREATE TABLE IF NOT EXISTS files (name TEXT PRIMARY KEY, owner TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE, size INTEGER NOT NULL, created_at INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS jobs (id TEXT PRIMARY KEY, owner TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE, created_at INTEGER NOT NULL, payload TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS projects (id TEXT PRIMARY KEY, owner TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE, created_at INTEGER NOT NULL, payload TEXT NOT NULL);
            CREATE INDEX IF NOT EXISTS jobs_owner_time ON jobs(owner, created_at);
            CREATE INDEX IF NOT EXISTS files_owner ON files(owner);
            CREATE INDEX IF NOT EXISTS projects_owner ON projects(owner);
            CREATE TABLE IF NOT EXISTS daily_usage (day INTEGER PRIMARY KEY, edits INTEGER NOT NULL DEFAULT 0, sessions INTEGER NOT NULL DEFAULT 0);
            CREATE TABLE IF NOT EXISTS owner_usage (owner TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE, day INTEGER NOT NULL, edits INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(owner,day));")?;
        let has_generation: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('sessions') WHERE name='generation')",
            [],
            |row| row.get(0),
        )?;
        if !has_generation {
            db.execute(
                "ALTER TABLE sessions ADD COLUMN generation INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        // Only migrate database-owned images; legacy unauthenticated files remain untouched.
        let names: Vec<String> = db
            .prepare("SELECT name FROM files")?
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        for name in names {
            if crate::storage::safe_file_name(&format!("/files/{name}")).is_ok()
                && data_dir.join(&name).is_file()
                && !media_dir.join(&name).exists()
            {
                std::fs::rename(data_dir.join(&name), media_dir.join(&name))
                    .context("migrate private image")?;
            }
        }
        // Accepted jobs cannot safely be replayed against a paid provider after a restart.
        db.execute("UPDATE jobs SET payload = json_set(payload, '$.status', 'failed', '$.message', 'The service restarted before this edit finished. Please try again.') WHERE json_extract(payload, '$.status') NOT IN ('completed', 'failed', 'cancelled')", [])?;
        Ok(Self {
            db: Arc::new(Mutex::new(db)),
            data_dir,
            media_dir,
            provider,
            workers: Arc::new(Semaphore::new(1)),
            queue: Arc::new(Semaphore::new(20)),
            uploads: Arc::new(Semaphore::new(2)),
            daily_limit: 12,
            global_daily_limit: 200,
            max_storage_bytes: 10_240 * 1024 * 1024,
            retention_days: 7,
            instance_lock: None,
        })
    }

    pub fn database(&self) -> Result<MutexGuard<'_, Connection>, ApiError> {
        self.db.lock().map_err(|_| ApiError::internal())
    }

    pub async fn cleanup(&self) -> Result<()> {
        let state = self.clone();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let db = state.db.lock().map_err(|_| anyhow::anyhow!("database lock poisoned"))?;
            let cutoff = crate::models::now().saturating_sub(state.retention_days * 86_400);
            let names: Vec<String> = db.prepare("SELECT name FROM files WHERE created_at < ?1
                AND NOT EXISTS (SELECT 1 FROM projects WHERE json_extract(payload,'$.preview_url')='/files/' || files.name)
                AND NOT EXISTS (SELECT 1 FROM jobs WHERE json_extract(payload,'$.status') NOT IN ('completed','failed','cancelled') AND (json_extract(payload,'$.source_url')='/files/' || files.name OR json_extract(payload,'$.reference_url')='/files/' || files.name)) LIMIT 1000")?
                .query_map([cutoff], |row| row.get(0))?.collect::<Result<_,_>>()?;
            for name in names {
                if crate::storage::safe_file_name(&format!("/files/{name}")).is_err() { continue; }
                match std::fs::remove_file(state.media_dir.join(&name)) {
                    Ok(()) => {},
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
                    Err(error) => { tracing::warn!(%error, "retention could not remove image"); continue; }
                }
                db.execute("DELETE FROM files WHERE name=?1", [&name])?;
            }
            db.execute("DELETE FROM jobs WHERE created_at < ?1", [crate::models::now().saturating_sub(30 * 86_400)])?;
            let first_day = (crate::models::now() / 86_400).saturating_sub(90);
            db.execute("DELETE FROM daily_usage WHERE day < ?1", [first_day])?;
            db.execute("DELETE FROM owner_usage WHERE day < ?1", [first_day])?;
            // Files abandoned before metadata commit belong only to the managed images directory.
            for entry in std::fs::read_dir(&state.media_dir)? {
                let entry = entry?;
                let name = entry.file_name().to_string_lossy().into_owned();
                let metadata = entry.metadata()?;
                if !metadata.is_file() || crate::storage::safe_file_name(&format!("/files/{name}")).is_err() || metadata.modified()?.elapsed().unwrap_or_default().as_secs() < 3600 { continue; }
                let tracked: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM files WHERE name=?1)", [&name], |row| row.get(0))?;
                if !tracked { std::fs::remove_file(entry.path()).context("remove abandoned image")?; }
            }
            Ok(())
        }).await??;
        Ok(())
    }
}
