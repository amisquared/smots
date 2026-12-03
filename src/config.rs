use std::fs;

use serde::Deserialize;

#[derive(Clone, Debug, Deserialize)]
pub struct Config {
    pub base_url: String,
    #[serde(default = "default_port")]
    pub port: u16,
    pub fh_base_url: Option<String>,
    pub builds_dir: std::path::PathBuf,
}

fn default_port() -> u16 {
    8080
}

impl Config {
    pub fn from_string(s: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(s)
    }

    pub fn from_file(path: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let contents = fs::read_to_string(path)?;
        Ok(toml::from_str(&contents)?)
    }
}
