use std::path::PathBuf;

use thrum_protocol::Sha256;

/// Artifact files on disk, addressed by their SHA-256: `<dir>/ab/abcdef…`.
#[derive(Debug, Clone)]
pub struct FileStore {
    dir: PathBuf,
}

impl FileStore {
    pub fn new(dir: PathBuf) -> FileStore {
        FileStore { dir }
    }

    fn path(&self, digest: &Sha256) -> PathBuf {
        let hex = digest.as_str();
        self.dir.join(&hex[..2]).join(hex)
    }

    pub async fn put(&self, bytes: &[u8]) -> std::io::Result<Sha256> {
        let digest = Sha256::of(bytes);
        let path = self.path(&digest);
        if tokio::fs::try_exists(&path).await? {
            return Ok(digest);
        }
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let tmp = path.with_extension(format!("tmp-{}", uuid::Uuid::new_v4()));
        tokio::fs::write(&tmp, bytes).await?;
        tokio::fs::rename(&tmp, &path).await?;
        Ok(digest)
    }

    pub async fn get(&self, digest: &Sha256) -> std::io::Result<Vec<u8>> {
        tokio::fs::read(self.path(digest)).await
    }
}
