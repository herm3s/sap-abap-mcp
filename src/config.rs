use crate::error::{AppError, Result};
use clap::{Parser, ValueEnum};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ConnectionType {
    Http,
    Rfc,
}

#[derive(Debug, Parser)]
#[command(
    name = "sap-abap-mcp",
    version,
    about = "Lightweight SAP ABAP ADT MCP stdio server with HTTP & dynamic RFC support"
)]
pub struct Cli {
    /// Path to .env file with SAP_URL, SAP_CLIENT, SAP_USERNAME, SAP_PASSWORD, SAP_LANGUAGE
    #[arg(long, env = "SAP_ENV_PATH")]
    pub env_path: Option<PathBuf>,

    /// Connection transport: http or rfc
    #[arg(long, value_enum)]
    pub connection_type: Option<ConnectionType>,

    /// Explicit SAP system number (2 digits) for RFC; derived from port (80XX -> XX) if omitted
    #[arg(long)]
    pub sysnr: Option<String>,

    /// Enforce read-only mode (write and activation tools are disabled and not exposed)
    #[arg(long, default_value_t = false)]
    pub readonly: bool,

    /// Comma-separated allowed packages for write operations (supports * suffix, e.g. Z*,Y*,$TMP)
    #[arg(long, default_value = "Z*,Y*,$TMP")]
    pub write_packages: String,

    /// Require a transport request number for non-local ($) packages
    #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
    pub require_transport: bool,

    /// Skip TLS certificate verification for self-signed HTTPS SAP servers
    #[arg(long, default_value_t = false)]
    pub insecure: bool,

    /// HTTP request timeout in seconds
    #[arg(long, default_value_t = 30)]
    pub timeout_secs: u64,

    /// Optional ABAP helper class implementing IF_OO_ADT_CLASSRUN for EnhancementRead/EnhancementUpdate
    #[arg(
        long,
        env = "SAP_ENHO_RUNNER_CLASS",
        default_value = "ZCL_ENH_SOURCE_RUN"
    )]
    pub enho_runner_class: String,

    /// Opt-in flag enabling EnhancementUpdate via the SE24 $TMP helper classrun (DEV only)
    #[arg(long, default_value_t = false)]
    pub enable_enho_write: bool,
}

#[derive(Debug, Clone)]
pub struct SapConfig {
    pub url: String,
    pub client: String,
    pub username: String,
    pub password: String,
    pub language: String,
    pub connection_type: ConnectionType,
    pub sysnr: String,
    pub readonly: bool,
    pub write_packages: Vec<String>,
    pub require_transport: bool,
    pub insecure: bool,
    pub timeout_secs: u64,
    pub enho_runner_class: String,
    pub enable_enho_write: bool,
}

impl SapConfig {
    pub fn from_cli(cli: &Cli) -> Result<Self> {
        let env_map = if let Some(path) = &cli.env_path {
            read_env_file(path)?
        } else {
            HashMap::new()
        };

        let pick_identity = |key: &str, default: Option<&str>| -> Option<String> {
            if cli.env_path.is_some() {
                env_map
                    .get(key)
                    .cloned()
                    .or_else(|| std::env::var(key).ok())
                    .or_else(|| default.map(str::to_string))
            } else {
                std::env::var(key)
                    .ok()
                    .or_else(|| env_map.get(key).cloned())
                    .or_else(|| default.map(str::to_string))
            }
        };

        let url = pick_identity("SAP_URL", None)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AppError::Config("Missing SAP_URL in --env-path or environment".into())
            })?;

        let parsed = Url::parse(&url)
            .map_err(|e| AppError::Config(format!("Invalid SAP_URL '{url}': {e}")))?;

        let client = pick_identity("SAP_CLIENT", Some("100")).unwrap_or_else(|| "100".into());
        let username = pick_identity("SAP_USERNAME", None)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AppError::Config("Missing SAP_USERNAME in --env-path or environment".into())
            })?;
        let password = pick_identity("SAP_PASSWORD", None)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AppError::Config("Missing SAP_PASSWORD in --env-path or environment".into())
            })?;
        let language = pick_identity("SAP_LANGUAGE", Some("EN"))
            .unwrap_or_else(|| "EN".into())
            .to_uppercase();

        let conn_str = cli
            .connection_type
            .map(|c| match c {
                ConnectionType::Http => "http".to_string(),
                ConnectionType::Rfc => "rfc".to_string(),
            })
            .or_else(|| std::env::var("SAP_CONNECTION_TYPE").ok())
            .or_else(|| env_map.get("SAP_CONNECTION_TYPE").cloned())
            .unwrap_or_else(|| "http".to_string());

        let connection_type = match conn_str.trim().to_ascii_lowercase().as_str() {
            "rfc" => ConnectionType::Rfc,
            "http" | "" => ConnectionType::Http,
            other => {
                return Err(AppError::Config(format!(
                    "Invalid SAP_CONNECTION_TYPE '{other}': expected 'http' or 'rfc'"
                )))
            }
        };

        let port = parsed.port_or_known_default().unwrap_or(8000);
        let derived_sysnr = if port >= 8000 {
            format!("{:02}", (port - 8000) % 100)
        } else {
            "00".to_string()
        };

        let sysnr = cli
            .sysnr
            .clone()
            .or_else(|| std::env::var("SAP_SYSNR").ok())
            .or_else(|| env_map.get("SAP_SYSNR").cloned())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or(derived_sysnr);

        let write_packages = cli
            .write_packages
            .split(',')
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| !s.is_empty())
            .collect();

        let enho_runner_class = {
            let trimmed = cli.enho_runner_class.trim().to_ascii_uppercase();
            if trimmed.is_empty() {
                "ZCL_ENH_SOURCE_RUN".to_string()
            } else {
                trimmed
            }
        };

        Ok(Self {
            url,
            client,
            username,
            password,
            language,
            connection_type,
            sysnr,
            readonly: cli.readonly,
            write_packages,
            require_transport: cli.require_transport,
            insecure: cli.insecure,
            timeout_secs: cli.timeout_secs.max(1),
            enho_runner_class,
            enable_enho_write: cli.enable_enho_write,
        })
    }

    pub fn host(&self) -> Result<String> {
        let parsed = Url::parse(&self.url)
            .map_err(|e| AppError::Config(format!("Invalid SAP_URL '{}': {e}", self.url)))?;
        parsed
            .host_str()
            .map(str::to_string)
            .ok_or_else(|| AppError::Config("SAP_URL does not contain a host".into()))
    }

    pub fn safety_policy(&self) -> SafetyPolicy {
        SafetyPolicy {
            readonly: self.readonly,
            write_packages: self.write_packages.clone(),
            require_transport: self.require_transport,
        }
    }

    pub fn enho_write_enabled(&self) -> bool {
        self.enable_enho_write && !self.readonly
    }
}

#[derive(Debug, Clone)]
pub struct SafetyPolicy {
    pub readonly: bool,
    pub write_packages: Vec<String>,
    pub require_transport: bool,
}

impl SafetyPolicy {
    pub fn check_write(
        &self,
        package: &str,
        object_name: &str,
        transport: Option<&str>,
    ) -> Result<()> {
        if self.readonly {
            return Err(AppError::Safety(
                "Server is running in --readonly mode; write operations are disabled.".into(),
            ));
        }

        let obj = object_name.trim().to_ascii_uppercase();
        if obj.is_empty() {
            return Err(AppError::Validation("Object name cannot be empty.".into()));
        }

        // Always block SAP standard namespace objects (must start with Z, Y, or /NAMESPACE/)
        let is_customer_obj = obj.starts_with('Z') || obj.starts_with('Y') || obj.starts_with('/');
        if !is_customer_obj {
            return Err(AppError::Safety(format!(
                "Refusing to modify standard SAP object '{obj}'. Only customer namespace (Z*, Y*, /.../) is permitted."
            )));
        }

        let pkg = package.trim().to_ascii_uppercase();
        if pkg.is_empty() {
            return Err(AppError::Safety(format!(
                "Cannot determine target package for '{obj}'; write blocked."
            )));
        }

        let pkg_allowed = self
            .write_packages
            .iter()
            .any(|pattern| glob_match(pattern, &pkg));
        if !pkg_allowed {
            return Err(AppError::Safety(format!(
                "Package '{pkg}' is not in allowed write_packages [{}].",
                self.write_packages.join(", ")
            )));
        }

        if self.require_transport && !pkg.starts_with('$') {
            let tr = transport.map(str::trim).filter(|s| !s.is_empty());
            if tr.is_none() {
                return Err(AppError::Safety(format!(
                    "Package '{pkg}' is transportable and --require-transport is enabled; provide a transport request."
                )));
            }
        }

        Ok(())
    }
}

fn glob_match(pattern: &str, value: &str) -> bool {
    if let Some(prefix) = pattern.strip_suffix('*') {
        value.starts_with(prefix)
    } else {
        pattern == value
    }
}

fn read_env_file(path: &Path) -> Result<HashMap<String, String>> {
    let raw = fs::read_to_string(path).map_err(|e| {
        AppError::Config(format!("Failed to read env file '{}': {e}", path.display()))
    })?;
    let mut map = HashMap::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            let key = k.trim().to_string();
            let val = v.trim().trim_matches('"').trim_matches('\'').to_string();
            if !key.is_empty() {
                map.insert(key, val);
            }
        }
    }
    Ok(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> SafetyPolicy {
        SafetyPolicy {
            readonly: false,
            write_packages: vec!["Z*".into(), "Y*".into(), "$TMP".into()],
            require_transport: true,
        }
    }

    #[test]
    fn blocks_readonly_mode() {
        let mut p = policy();
        p.readonly = true;
        assert!(p.check_write("$TMP", "ZTEST_PROG", None).is_err());
    }

    #[test]
    fn blocks_standard_sap_object() {
        let p = policy();
        assert!(p.check_write("$TMP", "CL_ABAP_TYPEDESCR", None).is_err());
    }

    #[test]
    fn blocks_disallowed_package() {
        let p = policy();
        assert!(p
            .check_write("BASIS", "ZTEST_PROG", Some("DEVK900001"))
            .is_err());
    }

    #[test]
    fn requires_transport_for_non_local_package() {
        let p = policy();
        assert!(p.check_write("ZDEV", "ZTEST_PROG", None).is_err());
        assert!(p
            .check_write("ZDEV", "ZTEST_PROG", Some("DEVK900001"))
            .is_ok());
    }

    #[test]
    fn allows_tmp_without_transport() {
        let p = policy();
        assert!(p.check_write("$TMP", "ZTEST_PROG", None).is_ok());
    }
}
