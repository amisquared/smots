use std::{fs::File, io::Read, path::Path};

use zip::ZipArchive;

pub fn read_file_from_archive(zip_path: &Path, file_path: &str) -> Result<String, Box<dyn std::error::Error>> {
    let zip_file = File::open(zip_path)?;
    let mut archive = ZipArchive::new(zip_file)?;
    let mut target_file = archive.by_name(file_path)?;
    let mut contents = String::new();
    target_file.read_to_string(&mut contents)?;

    Ok(contents)
}

#[cfg(test)]
mod tests {
    const ZIP_PATH: &str = "tests/test.zip";
    use super::*;

    #[test]
    fn read_existing_file_from_archive() {
        let contents = read_file_from_archive(ZIP_PATH, "inside.txt")
            .expect("Should read inside.txt");
        assert_eq!(contents, "Nice zip! Hope you don't mind me peeking...\n")
    }

    #[test]
    fn error_on_nonexisting_file() {
        let result = read_file_from_archive(ZIP_PATH, "orpheus.txt");
        assert!(result.is_err());
    }

    #[test]
    fn error_on_nonexisting_archive() {
        let result = read_file_from_archive("tests/you_are_imagining_this_.zip", "orpheus.txt");
        assert!(result.is_err());
    }
}