use serde::{Deserialize, Serialize};

use crate::index::BuildEntry;

/// Current LineageOS Updater response (lineage-24.0): a top-level array of
/// these objects, each with a nested `files[]` list.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Update {
    pub datetime: i64,
    pub files: Vec<File>,
    #[serde(rename = "type")]
    pub rom_type: String,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct File {
    pub filename: String,
    pub sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os_patch_level: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os_sdk_level: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ota_property_files: Option<String>,
    pub size: u64,
    pub url: String,
}

/// Legacy LineageOS v1 response used by older Updater clients.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LegacyResponse {
    pub response: Vec<LegacyBuild>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LegacyBuild {
    pub datetime: i64,
    pub filename: String,
    pub id: String,
    pub romtype: String,
    pub size: u64,
    pub url: String,
    pub version: String,
}

/// The Updater compares `{type}` with `ro.lineage.releasetype`, which is the
/// romtype token in the filename. Match it case-insensitively because the app
/// lowercases the value it sends.
pub fn matches_type(entry: &BuildEntry, requested: &str) -> bool {
    entry.romtype.eq_ignore_ascii_case(requested)
}

pub fn datetime(entry: &BuildEntry) -> i64 {
    entry
        .post_timestamp
        .or_else(|| build_date_epoch(&entry.build_date))
        .unwrap_or(0)
}

/// Converts a `YYYYMMDD` build date into a UNIX timestamp at 00:00 UTC.
/// Used only when the zip has no `post-timestamp`.
pub fn build_date_epoch(build_date: &str) -> Option<i64> {
    if build_date.len() != 8 || !build_date.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let year = build_date[0..4].parse().ok()?;
    let month: i64 = build_date[4..6].parse().ok()?;
    let day: i64 = build_date[6..8].parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    Some(days_from_civil(year, month, day) * 86_400)
}

/// Howard Hinnant's civil-date algorithm; days since 1970-01-01.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month_prime = (month + 9) % 12;
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

pub fn update_from_entry(entry: &BuildEntry, requested_type: &str) -> Update {
    Update {
        datetime: datetime(entry),
        files: vec![File {
            filename: entry.filename.clone(),
            sha256: entry.sha256.clone().unwrap_or_default(),
            os_patch_level: entry.os_patch_level.clone(),
            os_sdk_level: entry.os_sdk_level,
            ota_property_files: entry.ota_property_files.clone(),
            size: entry.size,
            url: entry.url.clone(),
        }],
        rom_type: requested_type.to_string(),
        version: entry.version.clone(),
    }
}

pub fn legacy_from_entry(entry: &BuildEntry, requested_type: &str) -> LegacyBuild {
    LegacyBuild {
        datetime: datetime(entry),
        filename: entry.filename.clone(),
        id: entry
            .sha256
            .clone()
            .unwrap_or_else(|| entry.filename.clone()),
        romtype: requested_type.to_string(),
        size: entry.size,
        url: entry.url.clone(),
        version: entry.version.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> BuildEntry {
        BuildEntry {
            oem: "tecno".into(),
            codename: "LH7n".into(),
            build_date: "20261202".into(),
            filename: "lineage-24.0-20261202-nightly-LH7n-signed.zip".into(),
            version: "24.0".into(),
            romtype: "nightly".into(),
            signed: true,
            official: true,
            size: 1234,
            sha256: Some("abc123".into()),
            url: "https://host/oem/tecno/LH7n/20261202/file.zip".into(),
            ota_type: Some("AB".into()),
            pre_device: Some("LH7n".into()),
            post_build: None,
            post_build_incremental: None,
            post_timestamp: None,
            os_patch_level: Some("2026-06-01".into()),
            os_sdk_level: Some(36),
            ota_property_files: Some("payload.bin:0:100".into()),
            zip_mtime: 0,
            scanned_at: 0,
            mismatch: false,
        }
    }

    #[test]
    fn date_epoch_is_midnight_utc() {
        assert_eq!(build_date_epoch("19700101"), Some(0));
        assert_eq!(build_date_epoch("20261202"), Some(1_796_169_600));
        assert_eq!(build_date_epoch("20261201"), Some(1_796_083_200));
        assert_eq!(build_date_epoch("2024-01-01"), None);
        assert_eq!(build_date_epoch("20241301"), None);
    }

    #[test]
    fn datetime_prefers_post_timestamp() {
        let mut entry = sample();
        assert_eq!(datetime(&entry), 1_796_169_600); // fallback from build_date
        entry.post_timestamp = Some(1_700_000_000);
        assert_eq!(datetime(&entry), 1_700_000_000);
    }

    #[test]
    fn matches_romtype_case_insensitively() {
        let entry = sample();
        assert!(matches_type(&entry, "nightly"));
        assert!(matches_type(&entry, "NIGHTLY"));
        assert!(!matches_type(&entry, "snapshot"));
    }

    #[test]
    fn maps_to_current_shape() {
        let update = update_from_entry(&sample(), "nightly");
        assert_eq!(update.rom_type, "nightly");
        assert_eq!(update.version, "24.0");
        assert_eq!(update.datetime, 1_796_169_600);
        assert_eq!(update.files.len(), 1);
        let file = &update.files[0];
        assert_eq!(file.filename, sample().filename);
        assert_eq!(file.sha256, "abc123");
        assert_eq!(file.size, 1234);
        assert_eq!(file.os_patch_level.as_deref(), Some("2026-06-01"));
        assert_eq!(file.os_sdk_level, Some(36));
        assert_eq!(
            file.ota_property_files.as_deref(),
            Some("payload.bin:0:100")
        );
    }
}
