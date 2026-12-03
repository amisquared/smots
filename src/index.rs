use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::config::Config;
use crate::metadata;
use crate::sidecar;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BuildEntry {
    pub oem: String,
    pub codename: String,
    pub build_date: String,
    pub filename: String,

    pub version: String,
    pub romtype: String,
    pub signed: bool,
    pub official: bool,

    pub size: u64,
    pub sha256: Option<String>,
    #[serde(default)]
    pub sha1: Option<String>,
    pub url: String,

    pub ota_type: Option<String>,
    pub pre_device: Option<String>,
    pub post_build: Option<String>,
    pub post_build_incremental: Option<String>,
    pub post_timestamp: Option<i64>,
    #[serde(default)]
    pub os_patch_level: Option<String>,
    #[serde(default)]
    pub os_sdk_level: Option<i32>,
    #[serde(default)]
    pub ota_property_files: Option<String>,

    pub zip_mtime: i64,
    pub scanned_at: i64,
    pub mismatch: bool,
}

pub type Index = HashMap<(String, String), Vec<BuildEntry>>;

#[derive(Debug, Clone)]
struct ParsedFilename {
    version: String,
    romtype: String,
    build_date: String,
    codename: String,
    signed: bool,
    official: bool,
}

/// Strips a case-insensitive `.zip` extension, returning the stem.
fn zip_stem(filename: &str) -> Option<&str> {
    let (stem, ext) = filename.rsplit_once('.')?;
    if ext.eq_ignore_ascii_case("zip") {
        Some(stem)
    } else {
        None
    }
}

/// `lineage-{ver}-{date}-{romtype}-{codename}[-signed].zip`
fn parse_filename(filename: &str) -> Option<ParsedFilename> {
    let stem = zip_stem(filename)?;
    let (stem, signed) = match stem.strip_suffix("-signed") {
        Some(s) => (s, true),
        None => (stem, false),
    };
    let parts: Vec<&str> = stem.splitn(5, '-').collect();
    if parts.len() != 5 || parts[0] != "lineage" {
        return None;
    }
    let build_date = parts[2];
    if !is_yyyymmdd(build_date) {
        return None;
    }
    Some(ParsedFilename {
        version: parts[1].into(),
        romtype: parts[3].into(),
        build_date: build_date.into(),
        codename: parts[4].into(),
        signed,
        // For LineageOS, the `-signed` suffix is what makes a build official.
        official: signed,
    })
}

fn read_dirs(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(dir) else {
        return out;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.push(path);
        }
    }
    out.sort();
    out
}

fn lossy_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn is_yyyymmdd(s: &str) -> bool {
    s.len() == 8 && s.chars().all(|c| c.is_ascii_digit())
}

/// A single date directory can contain several variants, so return all zips.
fn find_zips(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(dir) else {
        return out;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        let is_zip = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("zip"))
            .unwrap_or(false);
        if is_zip && path.is_file() {
            out.push(path);
        }
    }
    out.sort();
    out
}

fn mtime_secs(path: &Path) -> Result<i64, Box<dyn std::error::Error>> {
    let m = fs::metadata(path)?.modified()?;
    Ok(m.duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0))
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn resolve_url(zip_path: &Path, cfg: &Config) -> std::io::Result<String> {
    // 1) explicit `.url` sidecar wins
    if let Some(u) = sidecar::dl_url(zip_path)? {
        return Ok(u);
    }
    let rel = zip_path.strip_prefix(&cfg.builds_dir).unwrap_or(zip_path);
    let rel = rel.to_string_lossy().replace('\\', "/");
    // 2) fh_base_url mirrors the builds_dir tree directly; base_url points at
    // this server, whose download route is mounted under /oem.
    match &cfg.fh_base_url {
        Some(fh) => Ok(format!("{}/{}", fh.trim_end_matches('/'), rel)),
        None => Ok(format!(
            "{}/oem/{}",
            cfg.base_url.trim_end_matches('/'),
            rel
        )),
    }
}

fn validate(e: &BuildEntry, parsed: &ParsedFilename) -> bool {
    let mut ok = true;
    if parsed.codename != e.codename {
        eprintln!(
            "codename mismatch: dir={} filename={}",
            e.codename, parsed.codename
        );
        ok = false;
    }
    if parsed.build_date != e.build_date {
        eprintln!(
            "date mismatch: dir={} filename={}",
            e.build_date, parsed.build_date
        );
        ok = false;
    }
    if let Some(pre) = &e.pre_device
        && !pre
            .split(',')
            .map(str::trim)
            .any(|device| device.eq_ignore_ascii_case(&e.codename))
    {
        eprintln!("pre-device mismatch: dir={} meta={pre}", e.codename);
        ok = false;
    }
    ok
}

pub fn scan(root: &Path, cfg: &Config) -> Index {
    let mut idx: Index = HashMap::new();
    for oem_dir in read_dirs(root) {
        let oem = lossy_name(&oem_dir);
        for code_dir in read_dirs(&oem_dir) {
            let codename = lossy_name(&code_dir);
            for date_dir in read_dirs(&code_dir) {
                let build_date = lossy_name(&date_dir);
                if !is_yyyymmdd(&build_date) {
                    continue;
                }
                for zip_path in find_zips(&date_dir) {
                    match load_or_scan(&oem, &codename, &build_date, &zip_path, cfg) {
                        Ok(entry) => idx
                            .entry((oem.clone(), codename.clone()))
                            .or_default()
                            .push(entry),
                        Err(e) => eprintln!("scan {}: {e}", zip_path.display()),
                    }
                }
            }
        }
    }
    for builds in idx.values_mut() {
        builds.sort_by(|a, b| {
            b.build_date
                .cmp(&a.build_date) // newest first
                .then_with(|| a.filename.cmp(&b.filename))
        });
    }
    idx
}

fn load_or_scan(
    oem: &str,
    codename: &str,
    build_date: &str,
    zip_path: &Path,
    cfg: &Config,
) -> Result<BuildEntry, Box<dyn std::error::Error>> {
    let mtime = mtime_secs(zip_path)?;

    match sidecar::read_json::<BuildEntry>(zip_path) {
        Ok(Some(cached))
            if cached.zip_mtime == mtime
                && cached.build_date == build_date
                && cached.sha256.is_some()
                && cached.sha1.is_some() =>
        {
            return Ok(cached);
        }
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::InvalidData => {
            // A bad cache write should not permanently hide a build.
            eprintln!("corrupt cache {}: {e}; rescanning", zip_path.display());
            let _ = fs::remove_file(sidecar::sidecar_json_path(zip_path));
        }
        Err(e) => return Err(e.into()),
    }

    let filename = zip_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or("zip path has no filename")?;
    let parsed = parse_filename(&filename).ok_or_else(|| format!("bad filename: {filename}"))?;
    let zmeta = metadata::from_zip(zip_path)?;
    let mut sha256 = sidecar::sha256(zip_path)?;
    let mut sha1 = sidecar::sha1(zip_path)?;
    if sha256.is_none() || sha1.is_none() {
        eprintln!(
            "missing hash sidecar for {}; computing hashes now",
            zip_path.display()
        );
        let (computed_sha256, computed_sha1) = sidecar::file_hashes(zip_path)?;
        sha256.get_or_insert(computed_sha256);
        sha1.get_or_insert(computed_sha1);
    }
    let size = fs::metadata(zip_path)?.len();
    let url = resolve_url(zip_path, cfg)?;

    let mut entry = BuildEntry {
        oem: oem.into(),
        codename: codename.into(),
        build_date: build_date.into(),
        filename,

        version: parsed.version.clone(),
        romtype: parsed.romtype.clone(),
        signed: parsed.signed,
        official: parsed.official,

        size,
        sha256,
        sha1,
        url,

        ota_type: zmeta.ota_type,
        pre_device: zmeta.pre_device,
        post_build: zmeta.post_build,
        post_build_incremental: zmeta.post_build_incremental,
        post_timestamp: zmeta.post_timestamp,
        os_patch_level: zmeta.os_patch_level,
        os_sdk_level: zmeta.os_sdk_level,
        ota_property_files: zmeta.ota_property_files,

        zip_mtime: mtime,
        scanned_at: now_secs(),
        mismatch: false,
    };
    entry.mismatch = !validate(&entry, &parsed);
    sidecar::write_json(zip_path, &entry)?;
    Ok(entry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    use zip::write::SimpleFileOptions;

    #[test]
    fn parses_standard_filename() {
        let p = parse_filename("lineage-24.0-20261202-nightly-alioth-signed.zip").unwrap();
        assert_eq!(p.version, "24.0");
        assert_eq!(p.build_date, "20261202");
        assert_eq!(p.romtype, "nightly");
        assert_eq!(p.codename, "alioth");
        assert!(p.signed);
        assert!(p.official);
    }

    #[test]
    fn parses_unsigned_filename() {
        let p = parse_filename("lineage-24.0-20261202-nightly-alioth.zip").unwrap();
        assert!(!p.signed);
        assert!(!p.official);
        assert_eq!(p.codename, "alioth");
    }

    #[test]
    fn rejects_garbage_filename() {
        assert!(parse_filename("foo.zip").is_none());
        assert!(parse_filename("lineage-24.0-nodate-nightly-x.zip").is_none());
    }

    fn write_ota_zip(dir: &Path, filename: &str, device: &str) {
        let path = dir.join(filename);
        let file = fs::File::create(&path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        writer
            .start_file(
                "META-INF/com/android/metadata",
                SimpleFileOptions::default(),
            )
            .unwrap();
        let meta = format!(
            "ota-type=AB\n\
             pre-device={device}\n\
             post-build=lineage/{device}/{device}:14/AP2A.240905.003/20261202:user/release-keys\n\
             post-build-incremental=20261202\n\
             post-timestamp=1796169600\n"
        );
        writer.write_all(meta.as_bytes()).unwrap();
        writer.finish().unwrap();
    }

    fn test_config(root: &Path) -> Config {
        Config {
            base_url: "http://localhost:8080".into(),
            port: 8080,
            fh_base_url: None,
            builds_dir: root.to_path_buf(),
        }
    }

    #[test]
    fn scans_multiple_zips_per_date_dir() {
        let dir = tempfile::tempdir().unwrap();
        let date_dir = dir.path().join("tecno").join("LH7n").join("20261202");
        fs::create_dir_all(&date_dir).unwrap();
        write_ota_zip(
            &date_dir,
            "lineage-24.0-20261202-nightly-LH7n-signed.zip",
            "LH7n",
        );
        write_ota_zip(
            &date_dir,
            "lineage-24.0-20261202-snapshot-LH7n-signed.zip",
            "LH7n",
        );

        let cfg = test_config(dir.path());
        let idx = scan(dir.path(), &cfg);
        let builds = idx
            .get(&("tecno".to_string(), "LH7n".to_string()))
            .expect("indexed codename");

        assert_eq!(builds.len(), 2);
        assert!(builds.iter().all(|b| b.official));
        assert!(!builds.iter().any(|b| b.mismatch));
        let nightly = builds.iter().find(|b| b.romtype == "nightly").unwrap();
        assert_eq!(
            nightly.url,
            "http://localhost:8080/oem/tecno/LH7n/20261202/lineage-24.0-20261202-nightly-LH7n-signed.zip"
        );
        assert!(builds.iter().any(|b| b.romtype == "snapshot"));
    }

    #[test]
    fn resolves_url_from_fh_then_explicit_sidecar() {
        let dir = tempfile::tempdir().unwrap();
        let date_dir = dir.path().join("tecno").join("LH7n").join("20261202");
        fs::create_dir_all(&date_dir).unwrap();
        write_ota_zip(
            &date_dir,
            "lineage-24.0-20261202-nightly-LH7n-signed.zip",
            "LH7n",
        );
        write_ota_zip(
            &date_dir,
            "lineage-24.0-20261202-snapshot-LH7n-signed.zip",
            "LH7n",
        );
        fs::write(
            date_dir.join("lineage-24.0-20261202-snapshot-LH7n-signed.zip.url"),
            "https://cdn.example.com/custom.zip\n",
        )
        .unwrap();

        let mut cfg = test_config(dir.path());
        cfg.fh_base_url = Some("https://files.example.com/".into());
        let idx = scan(dir.path(), &cfg);
        let builds = &idx[&("tecno".to_string(), "LH7n".to_string())];

        let nightly = builds.iter().find(|b| b.romtype == "nightly").unwrap();
        assert_eq!(
            nightly.url,
            "https://files.example.com/tecno/LH7n/20261202/lineage-24.0-20261202-nightly-LH7n-signed.zip"
        );

        let snapshot = builds.iter().find(|b| b.romtype == "snapshot").unwrap();
        assert_eq!(snapshot.url, "https://cdn.example.com/custom.zip");
    }

    #[test]
    fn reuses_cache_when_mtime_and_date_match() {
        let dir = tempfile::tempdir().unwrap();
        let date_dir = dir.path().join("tecno").join("LH7n").join("20261202");
        fs::create_dir_all(&date_dir).unwrap();
        write_ota_zip(
            &date_dir,
            "lineage-24.0-20261202-nightly-LH7n-signed.zip",
            "LH7n",
        );

        let cfg = test_config(dir.path());
        let first = scan(dir.path(), &cfg);
        let second = scan(dir.path(), &cfg);
        let first = &first[&("tecno".to_string(), "LH7n".to_string())][0];
        let second = &second[&("tecno".to_string(), "LH7n".to_string())][0];
        assert_eq!(first.scanned_at, second.scanned_at);
    }

    #[test]
    fn accepts_comma_separated_pre_device() {
        let dir = tempfile::tempdir().unwrap();
        let date_dir = dir.path().join("xiaomi").join("alioth").join("20261202");
        fs::create_dir_all(&date_dir).unwrap();
        write_ota_zip(
            &date_dir,
            "lineage-24.0-20261202-nightly-alioth-signed.zip",
            "alioth,aliothin",
        );

        let cfg = test_config(dir.path());
        let idx = scan(dir.path(), &cfg);
        let build = &idx[&("xiaomi".to_string(), "alioth".to_string())][0];
        assert!(!build.mismatch);
    }

    #[test]
    fn flags_filename_date_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        let date_dir = dir.path().join("tecno").join("LH7n").join("20261202");
        fs::create_dir_all(&date_dir).unwrap();
        // Filename says 20261201 while the date directory says 20261202.
        write_ota_zip(
            &date_dir,
            "lineage-24.0-20261201-nightly-LH7n-signed.zip",
            "LH7n",
        );

        let cfg = test_config(dir.path());
        let idx = scan(dir.path(), &cfg);
        let build = &idx[&("tecno".to_string(), "LH7n".to_string())][0];
        assert!(build.mismatch);
    }
}
