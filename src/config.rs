use std::collections::HashSet;
use std::fs;
use std::io::{self, Read, Write};
use std::net::SocketAddr;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

pub struct Config {
    pub token: String,
    pub origins: HashSet<String>,
    pub hosts: HashSet<String>,
}

impl Config {
    pub fn load(addr: SocketAddr, origins: &str, token_file: &Path) -> io::Result<Self> {
        let mut allowed = HashSet::new();
        for origin in origins.split(',') {
            let origin = origin.trim().trim_end_matches('/');
            if !origin.is_empty() {
                allowed.insert(origin.to_string());
            }
        }

        let port = addr.port();
        let mut hosts = HashSet::new();
        for host in [
            format!("127.0.0.1:{port}"),
            format!("localhost:{port}"),
            format!("[::1]:{port}"),
        ] {
            // The built-in test page talks to itself, matching Go's CLI.
            allowed.insert(format!("http://{host}"));
            hosts.insert(host);
        }

        Ok(Self {
            token: load_or_create_token(token_file)?,
            origins: allowed,
            hosts,
        })
    }
}

pub fn load_or_create_token(path: &Path) -> io::Result<String> {
    if let Ok(token) = std::env::var("AXBRIDGE_TOKEN") {
        if !token.is_empty() {
            return Ok(token);
        }
    }

    if let Ok(bytes) = fs::read(path) {
        let token = String::from_utf8_lossy(&bytes).trim().to_string();
        if token.len() >= 32 {
            return Ok(token);
        }
    }

    let token = random_hex(24)?;

    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let mut file = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    writeln!(file, "{token}")?;

    Ok(token)
}

fn random_hex(bytes: usize) -> io::Result<String> {
    let mut raw = vec![0u8; bytes];
    fs::File::open("/dev/urandom")?.read_exact(&mut raw)?;
    let mut out = String::with_capacity(bytes * 2);
    for byte in raw {
        out.push_str(&format!("{byte:02x}"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_builtin_test_page_origin() {
        let path = std::env::temp_dir().join(format!(
            "axbridge-config-test-{}.token",
            std::process::id()
        ));
        let _ = fs::remove_file(&path);
        let addr = "127.0.0.1:8787".parse().unwrap();
        let cfg = Config::load(addr, "https://app.example.com", &path).unwrap();
        let _ = fs::remove_file(&path);
        assert!(cfg.hosts.contains("127.0.0.1:8787"));
        assert!(cfg.origins.contains("http://127.0.0.1:8787"));
        assert!(cfg.origins.contains("http://localhost:8787"));
        assert!(cfg.origins.contains("http://[::1]:8787"));
        assert!(cfg.origins.contains("https://app.example.com"));
        assert_eq!(cfg.origins.len(), 4);
    }
}
