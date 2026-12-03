use std::{fs::File, io::Read, path::Path};

use zip::ZipArchive;

pub fn read_file_from_archive(
    zip_path: &Path,
    file_path: &str,
) -> Result<String, Box<dyn std::error::Error>> {
    let zip_file = File::open(zip_path)?;
    let mut archive = ZipArchive::new(zip_file)?;
    let mut target_file = archive.by_name(file_path)?;
    let mut contents = String::new();
    target_file.read_to_string(&mut contents)?;

    Ok(contents)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/test.zip")
    }

    #[test]
    fn read_existing_file_from_archive() {
        let contents =
            read_file_from_archive(&fixture(), "inside.txt").expect("Should read inside.txt");
        assert_eq!(contents, "Nice zip! Hope you don't mind me peeking...\n")
    }

    #[test]
    fn error_on_nonexisting_file() {
        let result = read_file_from_archive(&fixture(), "orpheus.txt");
        assert!(result.is_err());
    }

    #[test]
    fn error_on_nonexisting_archive() {
        let missing =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/you_are_imagining_this_.zip");
        let result = read_file_from_archive(&missing, "orpheus.txt");
        assert!(result.is_err());
    }
}
