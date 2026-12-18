//! Quita secretos de lo que se guarda (historial y auditoría).

const MASK: &str = "[secreto oculto]";

fn token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// Sustituye lo que parece una clave o contraseña.
pub fn redact(s: &str) -> String {
    let mut out = s.to_string();
    // Bloques de claves privadas.
    while let Some(a) = out.find("-----BEGIN ") {
        let Some(end_tag) = out[a..].find("-----END ") else {
            break;
        };
        let after = a + end_tag;
        let close = out[after + 9..]
            .find("-----")
            .map(|i| after + 9 + i + 5)
            .unwrap_or(out.len());
        out.replace_range(a..close, MASK);
    }
    // Prefijos de tokens conocidos.
    for (prefix, min) in [
        ("sk-", 16),
        ("ghp_", 20),
        ("gho_", 20),
        ("github_pat_", 20),
        ("xoxb-", 16),
        ("xoxp-", 16),
        ("hf_", 20),
        ("AKIA", 16),
        ("AIza", 30),
        ("glpat-", 16),
    ] {
        let mut from = 0;
        while let Some(i) = out[from..].find(prefix) {
            let i = from + i;
            let start_ok = i == 0 || !token_char(out[..i].chars().next_back().unwrap_or(' '));
            let len = out[i + prefix.len()..]
                .chars()
                .take_while(|c| token_char(*c))
                .count();
            if start_ok && len >= min {
                out.replace_range(i..i + prefix.len() + len, MASK);
                from = i + MASK.len();
            } else {
                from = i + prefix.len();
            }
        }
    }
    // `password=…`, `token: …`, `Authorization: Bearer …`
    let lower = out.to_lowercase();
    let mut cuts: Vec<(usize, usize)> = Vec::new();
    for key in [
        "password", "passwd", "pwd", "secret", "api_key", "apikey", "token", "bearer ",
    ] {
        let mut from = 0;
        while let Some(i) = lower[from..].find(key) {
            let i = from + i;
            let mut j = i + key.len();
            let rest = &lower[j..];
            let sep = rest
                .chars()
                .take_while(|c| *c == ' ' || *c == '"' || *c == '\'')
                .count();
            j += sep;
            let has_sep =
                key.ends_with(' ') || lower[j..].starts_with('=') || lower[j..].starts_with(':');
            if has_sep {
                if !key.ends_with(' ') {
                    j += 1;
                }
                j += lower[j..]
                    .chars()
                    .take_while(|c| *c == ' ' || *c == '"' || *c == '\'')
                    .count();
                let v: usize = lower[j..]
                    .chars()
                    .take_while(|c| {
                        !c.is_whitespace() && *c != '"' && *c != '\'' && *c != ',' && *c != ';'
                    })
                    .map(|c| c.len_utf8())
                    .sum();
                if v >= 4 {
                    cuts.push((j, j + v));
                }
            }
            from = i + key.len();
        }
    }
    cuts.sort();
    cuts.dedup();
    for (a, b) in cuts.into_iter().rev() {
        if out.is_char_boundary(a) && out.is_char_boundary(b) {
            out.replace_range(a..b, MASK);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_secrets() {
        let s = "clave sk-abcdefghijklmnop1234 y ghp_ABCDEFGHIJKLMNOPQRSTUV12 password=hunter22 \
                 Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.x.y\n-----BEGIN OPENSSH PRIVATE KEY-----\nAAAA\n-----END OPENSSH PRIVATE KEY-----\nfin";
        let r = redact(s);
        assert!(!r.contains("abcdefghijklmnop"));
        assert!(!r.contains("ABCDEFGHIJKLMNOPQRSTUV"));
        assert!(!r.contains("hunter22"));
        assert!(!r.contains("eyJhbGci"));
        assert!(!r.contains("AAAA"));
        assert!(r.ends_with("fin"));
        // Lo normal no se toca.
        assert_eq!(
            redact("task-list y skip-this, token count 5"),
            "task-list y skip-this, token count 5"
        );
    }
}
