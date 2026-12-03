use std::{fs::File, io::Read};

use zip::ZipArchive;

pub fn read_file_from_archive(zip_path: &str, file_path: &str) -> Result<String, Box<dyn std::error::Error>> {
    let zip_file = File::open(zip_path)?;
    let mut archive = ZipArchive::new(zip_file)?;
    let mut target_file = archive.by_name(file_path)?;
    let mut contents = String::new();
    target_file.read_to_string(&mut contents)?;

    Ok(contents)
}