//! Connection profiles. Secrets are NEVER stored in the profile file:
//! a profile only names the environment variables that hold the keys.
use crate::error::{Error, Result};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Provider {
    Aws,
    CloudflareR2,
    Minio,
    Gcs,
    Custom,
}

impl Provider {
    /// Every provider, in the order a picker shows them.
    pub const ALL: [Provider; 5] = [Provider::Aws, Provider::CloudflareR2, Provider::Minio, Provider::Gcs, Provider::Custom];
    /// The name written in the profile file.
    pub fn key(&self) -> &'static str {
        match self {
            Provider::Aws => "aws",
            Provider::CloudflareR2 => "cloudflare-r2",
            Provider::Minio => "minio",
            Provider::Gcs => "gcs",
            Provider::Custom => "custom",
        }
    }
    pub fn from_key(key: &str) -> Option<Provider> {
        Provider::ALL.into_iter().find(|p| p.key() == key.trim().to_ascii_lowercase())
    }
    /// The name a person picks by.
    pub fn label(&self) -> &'static str {
        match self {
            Provider::Aws => "AWS S3",
            Provider::CloudflareR2 => "Cloudflare R2",
            Provider::Minio => "MinIO / self-hosted S3",
            Provider::Gcs => "Google Cloud Storage (S3 interop)",
            Provider::Custom => "Other S3-compatible",
        }
    }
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

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Profile {
    pub name: String,
    pub provider: Provider,
    /// e.g. https://<account>.r2.cloudflarestorage.com, http://localhost:9000.
    /// Omit for AWS (derived from region) and GCS (storage.googleapis.com).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bucket: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_style: Option<bool>,
    #[serde(default = "default_access_env")]
    pub access_key_env: String,
    #[serde(default = "default_secret_env")]
    pub secret_key_env: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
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
    /// What a profile must have before it is saved or used: a usable name,
    /// an endpoint where the provider needs one, env-var names (never the
    /// secret values themselves).
    pub fn validate(&self) -> Result<()> {
        let name = self.name.trim();
        if name.is_empty() || name.chars().any(|c| c.is_control() || c == '/' || c == '\\') {
            return Err(Error::Config("a connection needs a name without slashes".into()));
        }
        if let Some(e) = &self.endpoint {
            let e = e.trim();
            if !e.is_empty() && !e.starts_with("https://") && !e.starts_with("http://") {
                return Err(Error::Config(format!("endpoint '{e}' must start with https:// or http://")));
            }
        }
        self.endpoint()?;
        for var in [&self.access_key_env, &self.secret_key_env] {
            if var.trim().is_empty() || var.chars().any(|c| !(c.is_ascii_alphanumeric() || c == '_')) {
                return Err(Error::Config(format!("'{var}' is not an environment variable name")));
            }
        }
        Ok(())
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

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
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
            p.validate()?; // validate early
        }
        Ok(cfg)
    }
    pub fn load(path: &Path) -> Result<Self> {
        let s = std::fs::read_to_string(path)?;
        Self::from_toml(&s)
    }
    /// The file as the Settings page writes it. Secrets are not in here:
    /// a profile only names the environment variables that hold them.
    pub fn to_toml(&self) -> Result<String> {
        for p in &self.profile {
            p.validate()?;
        }
        toml::to_string_pretty(self).map_err(|e| Error::Config(e.to_string()))
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, self.to_toml()?)?;
        Ok(())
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
    fn toml_round_trip_keeps_profiles_and_no_secrets() {
        let cfg = Config::from_toml(SAMPLE).unwrap();
        let text = cfg.to_toml().unwrap();
        assert!(!text.contains("secret_key ="), "{text}");
        let back = Config::from_toml(&text).unwrap();
        assert_eq!(back.profile.len(), 4);
        assert_eq!(back.get("r2").unwrap().provider, Provider::CloudflareR2);
        assert_eq!(Provider::from_key("cloudflare-r2"), Some(Provider::CloudflareR2));
        assert_eq!(Provider::from_key("nope"), None);
    }
    #[test]
    fn bad_profiles_rejected() {
        for bad in [
            "[[profile]]\nname=\"a/b\"\nprovider=\"aws\"\n",
            "[[profile]]\nname=\"x\"\nprovider=\"minio\"\nendpoint=\"localhost:9000\"\n",
            "[[profile]]\nname=\"x\"\nprovider=\"aws\"\nsecret_key_env=\"not a var\"\n",
        ] {
            assert!(Config::from_toml(bad).is_err(), "{bad}");
        }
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
