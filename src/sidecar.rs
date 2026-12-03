use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};

// <zip_path>.<ext>
pub fn path_for(zip_path: &Path, ext: &str) -> PathBuf {
    let mut p = zip_path.as_os_str().to_owned();
    p.push(".");
    p.push(ext);
    PathBuf::from(p)
}

pub fn read_sidecar(zip_path: &Path, ext: &str) -> io::Result<Option<String>> {
    let p = path_for(zip_path, ext);
    match fs::read_to_string(&p) {
        Ok(s) => Ok(Some(s.trim().to_string())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

pub fn sidecar_json_path(zip_path: &Path) -> PathBuf {
    path_for(zip_path, "metadata.json")
}

pub fn write_json<T: serde::Serialize>(zip_path: &Path, value: &T) -> io::Result<()> {
    let p = sidecar_json_path(zip_path);
    let tmp = p.with_extension("metadata.json.tmp");
    let data = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    fs::write(&tmp, &data)?;
    fs::rename(&tmp, &p)?; // atomic replace
    Ok(())
}

pub fn read_json<T: serde::de::DeserializeOwned>(zip_path: &Path) -> io::Result<Option<T>> {
    match fs::read(sidecar_json_path(zip_path)) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

pub fn sha256(zip_path: &Path) -> io::Result<Option<String>> {
    let raw = match read_sidecar(zip_path, "sha256sum")? {
        Some(s) => Some(s),
        None => read_sidecar(zip_path, "sha256")?,
    };
    Ok(raw
        .map(|s| s.split_whitespace().next().unwrap_or("").to_string())
        .filter(|s| !s.is_empty()))
}

/// Streams the file through SHA-256. Used when no `.sha256sum` sidecar exists,
/// so the LineageOS API can still return the required `sha256` field.
pub fn file_sha256(zip_path: &Path) -> io::Result<String> {
    let mut file = fs::File::open(zip_path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

pub fn version(zip_path: &Path) -> io::Result<Option<String>> {
    read_sidecar(zip_path, "version")
}

pub fn dl_url(zip_path: &Path) -> io::Result<Option<String>> {
    read_sidecar(zip_path, "url")
}

pub fn changelog(zip_path: &Path) -> io::Result<Option<String>> {
    read_sidecar(zip_path, "changelog")
}
