use serde::{Deserialize, Serialize};
use std::path::Path;

#[cfg(feature = "telegram")]
pub(super) mod system;

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    #[default]
    System,
    Direct,
    Manual,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProxyType {
    #[default]
    Socks5,
    Http,
    Mtproto,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ConnectionSettings {
    pub mode: Mode,
    pub kind: ProxyType,
    pub host: String,
    pub port: String,
    pub username: String,
    pub password: String,
    pub secret: String,
}

impl ConnectionSettings {
    pub fn load(root: &Path) -> Result<Self, String> {
        match std::fs::read(root.join("telegram-connection.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|_| crate::tr("Telegram connection settings could not be read.")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(_) => Err(crate::tr("Telegram connection settings could not be read.")),
        }
    }

    pub fn save(&self, root: &Path) -> Result<(), String> {
        let write = || -> Result<(), Box<dyn std::error::Error>> {
            std::fs::create_dir_all(root)?;
            let mut file = tempfile::NamedTempFile::new_in(root)?;
            serde_json::to_writer(file.as_file_mut(), self)?;
            file.as_file().sync_all()?;
            file.persist(root.join("telegram-connection.json"))?;
            Ok(())
        };
        write().map_err(|_| crate::tr("Telegram connection settings could not be saved."))
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.mode == Mode::Manual {
            if url::Host::parse(self.host.trim()).is_err()
                && self.host.trim().parse::<std::net::Ipv6Addr>().is_err()
            {
                return Err(crate::tr("Enter a valid proxy server address."));
            }
            if !matches!(self.port.trim().parse::<u16>(), Ok(1..=65535)) {
                return Err(crate::tr("Enter a proxy port from 1 to 65535."));
            }
            if self.kind == ProxyType::Mtproto {
                let secret = self.secret.trim();
                if secret.len() < 32
                    || !secret.len().is_multiple_of(2)
                    || !secret.bytes().all(|byte| byte.is_ascii_hexdigit())
                {
                    return Err(crate::tr("Enter a valid hexadecimal MTProto secret."));
                }
            }
        }
        Ok(())
    }

    #[cfg(feature = "telegram")]
    pub(crate) fn manual_proxy(&self) -> serde_json::Value {
        use serde_json::json;
        let kind = match self.kind {
            ProxyType::Socks5 => json!({
                "@type": "proxyTypeSocks5", "username": self.username, "password": self.password
            }),
            ProxyType::Http => json!({
                "@type": "proxyTypeHttp", "username": self.username, "password": self.password,
                "http_only": false
            }),
            ProxyType::Mtproto => {
                json!({"@type": "proxyTypeMtproto", "secret": self.secret.trim()})
            }
        };
        json!({
            "@type": "proxy",
            "server": self.host.trim().trim_start_matches('[').trim_end_matches(']'),
            "port": self.port.trim().parse::<u16>().unwrap_or_default(),
            "type": kind
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_profiles_use_the_system_and_manual_credentials_survive_reload() {
        let root = tempfile::tempdir().unwrap();
        let mut settings = ConnectionSettings::load(root.path()).unwrap();
        assert!(settings.mode == Mode::System);
        settings.mode = Mode::Manual;
        settings.host = "::1".into();
        settings.port = "1080".into();
        settings.password = "synthetic password".into();
        settings.validate().unwrap();
        settings.save(root.path()).unwrap();
        assert!(ConnectionSettings::load(root.path()).unwrap() == settings);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file = root.path().join("telegram-connection.json");
            assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn rejects_invalid_manual_settings() {
        let mut settings = ConnectionSettings {
            mode: Mode::Manual,
            host: "user@proxy.example".into(),
            port: "80".into(),
            ..Default::default()
        };
        assert!(settings.validate().is_err());
        settings.host = "proxy.example".into();
        settings.port = "0".into();
        assert!(settings.validate().is_err());
        settings.port = "65535".into();
        settings.kind = ProxyType::Mtproto;
        assert!(settings.validate().is_err());
    }
}
