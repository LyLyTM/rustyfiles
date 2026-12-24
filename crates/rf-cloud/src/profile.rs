//! Connection profiles. Secrets are NEVER stored in the profile file:
//! a profile only names the environment variables that hold the keys.
use crate::error::{Error, Result};
use serde::Deserialize;
use std::fmt;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Provider {
    Aws,
    CloudflareR2,
    Minio,
    Gcs,
    Custom,
}

impl Provider {
    pub fn default_region(&self) -> &'static str {
        match self {
            Provider::Aws => "us-east-1",
            Provider::CloudflareR2 | Provider::Gcs => "auto",
            Provider::Minio | Provider::Custom => "us-east-1",
        }
    }
    pub fn default_path_style(&self) -> bool {
        !matches!(self, Provider::Aws)
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct Profile {
    pub name: String,
    pub provider: Provider,
    /// e.g. https://<account>.r2.cloudflarestorage.com, http://localhost:9000.
    /// Omit for AWS (derived from region) and GCS (storage.googleapis.com).
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default)]
    pub region: Option<String>,
    #[serde(default)]
    pub bucket: Option<String>,
    #[serde(default)]
    pub path_style: Option<bool>,
    #[serde(default = "default_access_env")]
    pub access_key_env: String,
    #[serde(default = "default_secret_env")]
    pub secret_key_env: String,
    #[serde(default)]
    pub session_token_env: Option<String>,
}
fn default_access_env() -> String { "AWS_ACCESS_KEY_ID".into() }
fn default_secret_env() -> String { "AWS_SECRET_ACCESS_KEY".into() }

impl Profile {
    pub fn region(&self) -> &str {
        self.region.as_deref().unwrap_or_else(|| self.provider.default_region())
    }
    pub fn path_style(&self) -> bool {
        self.path_style.unwrap_or_else(|| self.provider.default_path_style())
    }
    pub fn endpoint(&self) -> Result<String> {
        if let Some(e) = &self.endpoint {
            return Ok(e.trim_end_matches('/').to_string());
        }
        match self.provider {
            Provider::Aws => Ok(format!("https://s3.{}.amazonaws.com", self.region())),
            Provider::Gcs => Ok("https://storage.googleapis.com".into()),
            _ => Err(Error::Config(format!(
                "profile '{}' ({:?}) requires an endpoint",
                self.name, self.provider
            ))),
        }
    }
    pub fn credentials(&self) -> Result<Credentials> {
        let get = |var: &str| {
            std::env::var(var).map_err(|_| Error::MissingCredential { env_var: var.into() })
        };
        Ok(Credentials {
            access_key: get(&self.access_key_env)?,
            secret_key: get(&self.secret_key_env)?,
            session_token: match &self.session_token_env {
                Some(v) => std::env::var(v).ok(),
                None => std::env::var("AWS_SESSION_TOKEN").ok(),
            },
        })
    }
}

pub struct Credentials {
    pub access_key: String,
    pub secret_key: String,
    pub session_token: Option<String>,
}
// Never print secrets.
impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("access_key", &"***")
            .field("secret_key", &"***")
            .field("session_token", &self.session_token.as_ref().map(|_| "***"))
            .finish()
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Config {
    #[serde(default)]
    pub profile: Vec<Profile>,
}

impl Config {
    pub fn from_toml(s: &str) -> Result<Self> {
        let cfg: Config = toml::from_str(s).map_err(|e| Error::Config(e.to_string()))?;
        let mut names = std::collections::HashSet::new();
        for p in &cfg.profile {
            if !names.insert(&p.name) {
                return Err(Error::Config(format!("duplicate profile name '{}'", p.name)));
            }
            p.endpoint()?; // validate early
        }
        Ok(cfg)
    }
    pub fn load(path: &Path) -> Result<Self> {
        let s = std::fs::read_to_string(path)?;
        Self::from_toml(&s)
    }
    pub fn get(&self, name: &str) -> Option<&Profile> {
        self.profile.iter().find(|p| p.name == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SAMPLE: &str = r#"
[[profile]]
name = "aws-main"
provider = "aws"
region = "ap-southeast-1"
bucket = "my-bucket"

[[profile]]
name = "r2"
provider = "cloudflare-r2"
endpoint = "https://abc123.r2.cloudflarestorage.com"
access_key_env = "R2_ACCESS_KEY_ID"
secret_key_env = "R2_SECRET_ACCESS_KEY"

[[profile]]
name = "home-minio"
provider = "minio"
endpoint = "http://192.168.1.10:9000"

[[profile]]
name = "gcs"
provider = "gcs"
"#;
    #[test]
    fn parse_and_defaults() {
        let cfg = Config::from_toml(SAMPLE).unwrap();
        assert_eq!(cfg.profile.len(), 4);
        let aws = cfg.get("aws-main").unwrap();
        assert_eq!(aws.endpoint().unwrap(), "https://s3.ap-southeast-1.amazonaws.com");
        assert!(!aws.path_style());
        let r2 = cfg.get("r2").unwrap();
        assert_eq!(r2.region(), "auto");
        assert!(r2.path_style());
        assert_eq!(cfg.get("gcs").unwrap().endpoint().unwrap(), "https://storage.googleapis.com");
        assert_eq!(cfg.get("home-minio").unwrap().region(), "us-east-1");
    }
    #[test]
    fn missing_endpoint_rejected() {
        let bad = "[[profile]]\nname=\"x\"\nprovider=\"minio\"\n";
        assert!(Config::from_toml(bad).is_err());
    }
    #[test]
    fn credentials_from_env_and_redacted() {
        // Edition 2024: set_var is unsafe because other threads may read the
        // environment concurrently; these names are test-only.
        unsafe {
            std::env::set_var("RF_TEST_ACCESS", "AKTEST");
            std::env::set_var("RF_TEST_SECRET", "shh-do-not-print");
        }
        let cfg = Config::from_toml(
            "[[profile]]\nname=\"x\"\nprovider=\"aws\"\naccess_key_env=\"RF_TEST_ACCESS\"\nsecret_key_env=\"RF_TEST_SECRET\"\n",
        )
        .unwrap();
        let cred = cfg.get("x").unwrap().credentials().unwrap();
        assert_eq!(cred.access_key, "AKTEST");
        assert!(!format!("{cred:?}").contains("shh-do-not-print"));
    }
}
