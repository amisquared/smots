use std::{collections::HashMap, path::Path};

use crate::zip;

pub struct ZipMeta {
    pub ota_type: Option<String>,
    pub pre_device: Option<String>,
    pub post_build: Option<String>,
    pub post_build_incremental: Option<String>,
    pub post_timestamp: Option<i64>,
    /// `post-security-patch-level` from the OTA metadata.
    pub os_patch_level: Option<String>,
    /// `post-sdk-level` from the OTA metadata.
    pub os_sdk_level: Option<i32>,
    /// `ota-property-files`, used by the LineageOS updater for range requests.
    pub ota_property_files: Option<String>,
}

pub fn from_zip(zip_path: &Path) -> Result<ZipMeta, Box<dyn std::error::Error>> {
    let contents = zip::read_file_from_archive(zip_path, "META-INF/com/android/metadata")?;
    let kv = parse_kv(&contents);
    Ok(ZipMeta {
        ota_type: kv.get("ota-type").cloned(),
        pre_device: kv.get("pre-device").cloned(),
        post_build: kv.get("post-build").cloned(),
        post_build_incremental: kv.get("post-build-incremental").cloned(),
        post_timestamp: kv.get("post-timestamp").and_then(|s| s.parse().ok()),
        os_patch_level: kv.get("post-security-patch-level").cloned(),
        os_sdk_level: kv.get("post-sdk-level").and_then(|s| s.parse().ok()),
        ota_property_files: kv.get("ota-property-files").cloned(),
    })
}

fn parse_kv(s: &str) -> HashMap<String, String> {
    s.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let (k, v) = line.split_once('=')?;
            Some((k.trim().to_string(), v.trim().to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::path::PathBuf;

    use ::zip::write::SimpleFileOptions;

    fn make_zip(metadata: Option<&str>) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.zip");
        let file = std::fs::File::create(&path).unwrap();
        let mut writer = ::zip::ZipWriter::new(file);
        if let Some(metadata) = metadata {
            writer
                .start_file(
                    "META-INF/com/android/metadata",
                    SimpleFileOptions::default(),
                )
                .unwrap();
            writer.write_all(metadata.as_bytes()).unwrap();
        }
        writer.finish().unwrap();
        (dir, path)
    }

    const REALISTIC: &str = "\
# comment line
ota-type=AB
pre-device=LH7n
post-build=lineage/LH7n/LH7n:14/AP2A.240905.003/20261202:user/release-keys
post-build-incremental=20261202
post-timestamp=1796169600
post-sdk-level=36
post-security-patch-level=2026-06-01
ota-property-files=payload_metadata.bin:4662:187245,payload.bin:4662:1926274191
";

    #[test]
    fn parses_realistic_metadata() {
        let (_dir, path) = make_zip(Some(REALISTIC));
        let meta = from_zip(&path).unwrap();
        assert_eq!(meta.ota_type.as_deref(), Some("AB"));
        assert_eq!(meta.pre_device.as_deref(), Some("LH7n"));
        assert_eq!(
            meta.post_build.as_deref(),
            Some("lineage/LH7n/LH7n:14/AP2A.240905.003/20261202:user/release-keys")
        );
        assert_eq!(meta.post_build_incremental.as_deref(), Some("20261202"));
        assert_eq!(meta.post_timestamp, Some(1796169600));
        assert_eq!(meta.os_sdk_level, Some(36));
        assert_eq!(meta.os_patch_level.as_deref(), Some("2026-06-01"));
        assert_eq!(
            meta.ota_property_files.as_deref(),
            Some("payload_metadata.bin:4662:187245,payload.bin:4662:1926274191")
        );
    }

    #[test]
    fn missing_metadata_entry_is_an_error() {
        let (_dir, path) = make_zip(None);
        assert!(from_zip(&path).is_err());
    }

    #[test]
    fn missing_keys_become_none() {
        let (_dir, path) = make_zip(Some("ota-type=AB\n"));
        let meta = from_zip(&path).unwrap();
        assert_eq!(meta.ota_type.as_deref(), Some("AB"));
        assert!(meta.pre_device.is_none());
        assert!(meta.post_timestamp.is_none());
    }
}
