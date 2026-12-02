use std::fs;

use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct Config {
    base_url: String,
    port: Option<u8>,
    fh_base_url: Option<String>,
}

impl Config {
    pub fn from_string(s: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(s)
    }

    pub fn from_file(path: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let contents = fs::read_to_string(&path)?;
        Ok(toml::from_str(&contents)?)
    }
}