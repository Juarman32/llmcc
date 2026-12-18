//! `server.json` en la carpeta de datos: dirección y acceso.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const FILE: &str = "server.json";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    /// `0.0.0.0:8484` por defecto.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listen: Option<String>,
    #[serde(default)]
    pub user: Option<String>,
    /// Hash de la contraseña en hexadecimal: sha256(sal + contraseña) y, si
    /// `iterations` > 0, esas vueltas más de sha256(hash + sal + contraseña).
    #[serde(default)]
    pub password_sha256: Option<String>,
    #[serde(default)]
    pub salt: Option<String>,
    /// 0 = formato antiguo (una sola vuelta).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub iterations: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// Vueltas para las contraseñas nuevas (~0,1 s en un servidor normal).
pub const ITERATIONS: u32 = 200_000;

impl Config {
    pub fn has_password(&self) -> bool {
        self.user.is_some() && self.password_sha256.is_some()
    }
    pub fn check(&self, user: &str, password: &str) -> bool {
        match (&self.user, &self.password_sha256) {
            (Some(u), Some(h)) => {
                let got = hash(
                    self.salt.as_deref().unwrap_or(""),
                    password,
                    self.iterations,
                );
                // Comparación sin atajos.
                u == user
                    && got.len() == h.len()
                    && got
                        .bytes()
                        .zip(h.bytes())
                        .fold(0u8, |a, (x, y)| a | (x ^ y))
                        == 0
            }
            _ => false,
        }
    }
}

pub fn default_home() -> PathBuf {
    if let Some(h) = std::env::var_os("LLMCC_HOME") {
        return PathBuf::from(h);
    }
    #[cfg(unix)]
    if unsafe { libc_geteuid() } == 0 {
        return PathBuf::from("/var/lib/llmcc");
    }
    if let Some(h) = std::env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(h).join("llmcc");
    }
    if let Some(h) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        return PathBuf::from(h).join(".local/share/llmcc");
    }
    PathBuf::from("llmcc-data")
}

#[cfg(unix)]
unsafe extern "C" {
    #[link_name = "geteuid"]
    fn libc_geteuid() -> u32;
}

fn hash(salt: &str, password: &str, iterations: u32) -> String {
    let mut d = Sha256::digest(format!("{salt}{password}").as_bytes());
    for _ in 0..iterations {
        let mut h = Sha256::new();
        h.update(d);
        h.update(salt.as_bytes());
        h.update(password.as_bytes());
        d = h.finalize();
    }
    d.iter().map(|b| format!("{b:02x}")).collect()
}

/// `n` bytes aleatorios del sistema, en hexadecimal.
pub fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).expect("generador aleatorio del sistema");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Nombre de usuario válido para la web: letras, números y `._-`.
pub fn valid_user(u: &str) -> bool {
    !u.is_empty() && u.len() <= 64 && u.chars().all(|c| c.is_alphanumeric() || "._-".contains(c))
}

pub fn load(home: &Path) -> Config {
    std::fs::read_to_string(home.join(FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn set_password(home: &Path, user: &str, password: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(home)?;
    let mut c = load(home);
    let salt = random_hex(16);
    c.password_sha256 = Some(hash(&salt, password, ITERATIONS));
    c.salt = Some(salt);
    c.iterations = ITERATIONS;
    c.user = Some(user.to_string());
    let p = home.join(FILE);
    std::fs::write(
        &p,
        serde_json::to_string_pretty(&c).unwrap_or_default() + "\n",
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600));
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_roundtrip() {
        let d = std::env::temp_dir().join(format!("llmcc-server-test-{}", std::process::id()));
        set_password(&d, "j", "secreto ñ").unwrap();
        let c = load(&d);
        assert!(c.check("j", "secreto ñ"));
        assert!(!c.check("j", "otro"));
        assert!(!c.check("x", "secreto ñ"));
        assert_eq!(c.iterations, ITERATIONS);
        // El formato antiguo (una vuelta) sigue valiendo.
        let old = Config {
            user: Some("j".into()),
            password_sha256: Some(hash("sal", "x", 0)),
            salt: Some("sal".into()),
            ..Default::default()
        };
        assert!(old.check("j", "x"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
