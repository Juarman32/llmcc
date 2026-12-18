//! Búsqueda web (DuckDuckGo HTML sin clave, SearXNG, Brave), página → texto y
//! descargas.

use serde::{Deserialize, Serialize};

pub const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) LLMCC-agent/0.1";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Hit {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

/// Motor de búsqueda configurado.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum SearchEngine {
    #[default]
    DuckDuckGo,
    Searxng {
        url: String,
    },
    /// Clave en el Administrador de credenciales (`LLMCC/brave`).
    Brave,
}

pub fn encode(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            o.push(b as char);
        } else if b == b' ' {
            o.push('+');
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

pub fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                let hex = |c: u8| (c as char).to_digit(16);
                match hex(b[i + 1])
                    .zip(hex(b[i + 2]))
                    .map(|(h, l)| (h * 16 + l) as u8)
                    .ok_or(())
                {
                    Ok(v) => {
                        out.push(v);
                        i += 3;
                    }
                    Err(_) => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn entity(name: &str) -> Option<String> {
    Some(match name {
        "amp" => "&".into(),
        "lt" => "<".into(),
        "gt" => ">".into(),
        "quot" => "\"".into(),
        "apos" | "#39" | "#x27" => "'".into(),
        "nbsp" => " ".into(),
        "ndash" => "–".into(),
        "mdash" => "—".into(),
        "hellip" => "…".into(),
        "laquo" => "«".into(),
        "raquo" => "»".into(),
        n if n.starts_with("#x") || n.starts_with("#X") => {
            char::from_u32(u32::from_str_radix(&n[2..], 16).ok()?)?.to_string()
        }
        n if n.starts_with('#') => char::from_u32(n[1..].parse().ok()?)?.to_string(),
        _ => return None,
    })
}

pub fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 1..];
        match tail
            .find(';')
            .filter(|&j| j <= 8)
            .and_then(|j| entity(&tail[..j]).map(|e| (j, e)))
        {
            Some((j, e)) => {
                out.push_str(&e);
                rest = &tail[j + 1..];
            }
            None => {
                out.push('&');
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out
}

/// HTML → texto legible: sin scripts, estilos ni menús; párrafos y títulos en
/// líneas; enlaces como `texto (url)` si se pide.
pub fn html_to_text(html: &str) -> (Option<String>, String) {
    let lower = html.to_lowercase();
    let title = lower.find("<title").and_then(|a| {
        let a = a + lower[a..].find('>')? + 1;
        let b = a + lower[a..].find("</title")?;
        Some(unescape(html[a..b].trim()))
    });
    let mut out = String::new();
    let mut i = 0;
    let b = html.as_bytes();
    let skip_tags = [
        "script", "style", "noscript", "svg", "nav", "footer", "header", "form", "template",
        "iframe",
    ];
    while i < b.len() {
        if b[i] == b'<' {
            let end = match lower[i..].find('>') {
                Some(e) => i + e,
                None => break,
            };
            let tag = &lower[i + 1..end];
            let name: String = tag
                .trim_start_matches('/')
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric())
                .collect();
            if tag.starts_with("!--") {
                i = lower[i..].find("-->").map(|e| i + e + 3).unwrap_or(b.len());
                continue;
            }
            if !tag.starts_with('/') && skip_tags.contains(&name.as_str()) {
                let close = format!("</{name}");
                i = lower[end..]
                    .find(&close)
                    .map(|e| end + e)
                    .and_then(|p| lower[p..].find('>').map(|q| p + q + 1))
                    .unwrap_or(b.len());
                continue;
            }
            if matches!(
                name.as_str(),
                "p" | "div"
                    | "br"
                    | "li"
                    | "tr"
                    | "h1"
                    | "h2"
                    | "h3"
                    | "h4"
                    | "h5"
                    | "h6"
                    | "section"
                    | "article"
                    | "pre"
                    | "table"
                    | "ul"
                    | "ol"
                    | "blockquote"
            ) {
                out.push('\n');
                if !tag.starts_with('/') && name.starts_with('h') && name.len() == 2 {
                    out.push_str(&"#".repeat(name[1..].parse::<usize>().unwrap_or(1)));
                    out.push(' ');
                }
                if name == "li" && !tag.starts_with('/') {
                    out.push_str("- ");
                }
            } else if matches!(name.as_str(), "td" | "th") {
                out.push_str(" | ");
            }
            i = end + 1;
        } else {
            let next = lower[i..].find('<').map(|e| i + e).unwrap_or(b.len());
            out.push_str(&unescape(&html[i..next]));
            i = next;
        }
    }
    // Espacios: una línea en blanco como mucho, sin espacios repetidos.
    let mut clean = String::new();
    let mut blank = 0;
    for l in out.lines() {
        let l: String = l.split_whitespace().collect::<Vec<_>>().join(" ");
        if l.is_empty() {
            blank += 1;
            if blank == 1 && !clean.is_empty() {
                clean.push('\n');
            }
        } else {
            blank = 0;
            clean.push_str(&l);
            clean.push('\n');
        }
    }
    (title, clean.trim().to_string())
}

/// Resultados de la página HTML de DuckDuckGo.
pub fn parse_ddg(html: &str) -> Vec<Hit> {
    let mut out = Vec::new();
    for block in html.split("class=\"result__a\"").skip(1) {
        let href = block
            .find("href=\"")
            .map(|i| &block[i + 6..])
            .and_then(|r| r.find('"').map(|j| &r[..j]))
            .unwrap_or_default();
        let url = match href.find("uddg=") {
            Some(i) => decode(href[i + 5..].split('&').next().unwrap_or_default()),
            None => unescape(href),
        };
        let title = block
            .find('>')
            .and_then(|i| {
                block[i + 1..]
                    .find("</a>")
                    .map(|j| &block[i + 1..i + 1 + j])
            })
            .map(|t| html_to_text(t).1)
            .unwrap_or_default();
        let snippet = block
            .find("result__snippet")
            .and_then(|i| block[i..].find('>').map(|j| i + j + 1))
            .and_then(|s| {
                block[s..]
                    .find("</a>")
                    .or(block[s..].find("</div>"))
                    .map(|e| &block[s..s + e])
            })
            .map(|t| html_to_text(t).1.replace('\n', " "))
            .unwrap_or_default();
        if url.starts_with("http") && !url.contains("duckduckgo.com/y.js") {
            out.push(Hit {
                title,
                url,
                snippet,
            });
        }
    }
    out
}

pub fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent(UA)
        .timeout(std::time::Duration::from_secs(25))
        .build()
        .unwrap_or_default()
}

/// Búsqueda en Wikipedia (API pública, sin clave): español y, si no hay nada, inglés.
async fn wikipedia(c: &reqwest::Client, q: &str, max: usize) -> Result<Vec<Hit>, String> {
    for lang in ["es", "en"] {
        let u = format!(
            "https://{lang}.wikipedia.org/w/api.php?action=query&list=search&format=json&srlimit={}&srsearch={}",
            max.clamp(1, 10),
            encode(q)
        );
        let v: serde_json::Value = c
            .get(u)
            .send()
            .await
            .map_err(|e| e.to_string())?
            .json()
            .await
            .map_err(|e| e.to_string())?;
        let hits: Vec<Hit> = v["query"]["search"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|r| {
                        let title = r["title"].as_str().unwrap_or_default();
                        Hit {
                            title: title.into(),
                            url: format!(
                                "https://{lang}.wikipedia.org/wiki/{}",
                                encode(&title.replace(' ', "_"))
                            ),
                            snippet: html_to_text(r["snippet"].as_str().unwrap_or_default()).1,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        if !hits.is_empty() {
            return Ok(hits);
        }
    }
    Ok(vec![])
}

pub async fn search(engine: &SearchEngine, q: &str, max: usize) -> Result<Vec<Hit>, String> {
    let c = client();
    let hits = match engine {
        SearchEngine::DuckDuckGo => {
            let r = c
                .post("https://html.duckduckgo.com/html/")
                .header("Content-Type", "application/x-www-form-urlencoded")
                .body(format!("q={}&kl=es-es", encode(q)))
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let t = r.text().await.map_err(|e| e.to_string())?;
            let h = parse_ddg(&t);
            if h.is_empty() && t.contains("anomaly") {
                // DuckDuckGo pide verificación: no se intenta saltar; se
                // consulta la API pública de Wikipedia y se avisa.
                let w = wikipedia(&c, q, max).await.unwrap_or_default();
                if w.is_empty() {
                    return Err("DuckDuckGo pide verificación (demasiadas búsquedas seguidas) y Wikipedia no tiene nada: prueba en un rato o configura SearXNG o Brave".into());
                }
                let mut out = vec![Hit {
                    title: "Aviso".into(),
                    url: String::new(),
                    snippet:
                        "DuckDuckGo no ha respondido (pide verificación); resultados de Wikipedia"
                            .into(),
                }];
                out.extend(w);
                return Ok(out);
            }
            h
        }
        SearchEngine::Searxng { url } => {
            let u = format!(
                "{}/search?q={}&format=json",
                url.trim_end_matches('/'),
                encode(q)
            );
            let v: serde_json::Value = c
                .get(u)
                .send()
                .await
                .map_err(|e| e.to_string())?
                .json()
                .await
                .map_err(|e| e.to_string())?;
            v["results"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|r| Hit {
                            title: r["title"].as_str().unwrap_or_default().into(),
                            url: r["url"].as_str().unwrap_or_default().into(),
                            snippet: r["content"].as_str().unwrap_or_default().into(),
                        })
                        .collect()
                })
                .unwrap_or_default()
        }
        SearchEngine::Brave => {
            let key = keyring::Entry::new("LLMCC", "brave")
                .and_then(|e| e.get_password())
                .map_err(|_| "no hay clave de Brave guardada".to_string())?;
            let u = format!(
                "https://api.search.brave.com/res/v1/web/search?q={}",
                encode(q)
            );
            let v: serde_json::Value = c
                .get(u)
                .header("X-Subscription-Token", key)
                .send()
                .await
                .map_err(|e| e.to_string())?
                .json()
                .await
                .map_err(|e| e.to_string())?;
            v["web"]["results"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|r| Hit {
                            title: r["title"].as_str().unwrap_or_default().into(),
                            url: r["url"].as_str().unwrap_or_default().into(),
                            snippet: html_to_text(r["description"].as_str().unwrap_or_default()).1,
                        })
                        .collect()
                })
                .unwrap_or_default()
        }
    };
    Ok(hits.into_iter().take(max).collect())
}

/// Página → texto (máx. `limit` caracteres desde `offset`).
pub async fn fetch_text(url: &str, offset: usize, limit: usize) -> Result<String, String> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("solo URLs http(s)".into());
    }
    let r = client().get(url).send().await.map_err(|e| e.to_string())?;
    let status = r.status();
    let ctype = r
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_lowercase();
    let bytes = r.bytes().await.map_err(|e| e.to_string())?;
    if bytes.len() > 8 * 1024 * 1024 {
        return Err("la página pesa más de 8 MB".into());
    }
    let raw = String::from_utf8_lossy(&bytes);
    let (title, text) = if ctype.contains("html") || raw.trim_start().starts_with('<') {
        html_to_text(&raw)
    } else if ctype.starts_with("text/") || ctype.contains("json") || ctype.contains("xml") {
        (None, raw.into_owned())
    } else {
        return Err(format!(
            "no es texto ({ctype}); usa download para guardarlo"
        ));
    };
    let chars: Vec<char> = text.chars().collect();
    let end = (offset + limit).min(chars.len());
    let slice: String = chars
        .get(offset..end)
        .map(|c| c.iter().collect())
        .unwrap_or_default();
    Ok(format!(
        "HTTP {}{}\n{}{}",
        status.as_u16(),
        title.map(|t| format!(" · {t}")).unwrap_or_default(),
        slice,
        if end < chars.len() {
            format!(
                "\n[… {} caracteres más: pide offset={end}]",
                chars.len() - end
            )
        } else {
            String::new()
        }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_and_ddg() {
        let (t, x) = html_to_text(
            "<html><head><title>Hola &amp; adiós</title><style>x{}</style></head><body><nav>menu</nav><h2>Título</h2><p>Uno&nbsp;dos <b>tres</b></p><script>alert(1)</script><ul><li>a</li><li>b</li></ul></body></html>",
        );
        assert_eq!(t.as_deref(), Some("Hola & adiós"));
        assert!(x.contains("## Título"));
        assert!(x.contains("Uno dos tres"));
        assert!(x.contains("- a"));
        assert!(!x.contains("alert") && !x.contains("menu"));
        let ddg = r#"<div class="result"><h2><a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fgithub.com%2Fggml-org%2Fllama.cpp&amp;rut=x">llama.cpp <b>GitHub</b></a></h2><a class="result__snippet" href="x">LLM inference in C/C++</a></div>"#;
        let h = parse_ddg(ddg);
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].url, "https://github.com/ggml-org/llama.cpp");
        assert_eq!(h[0].title, "llama.cpp GitHub");
        assert_eq!(h[0].snippet, "LLM inference in C/C++");
        assert_eq!(decode(&encode("a b/ñ?")), "a b/ñ?");
    }
}

#[cfg(test)]
mod red {
    /// Usa la red: `cargo test -p llmcc-core wikipedia_real -- --ignored`.
    #[tokio::test]
    #[ignore]
    async fn wikipedia_real() {
        let h = super::wikipedia(&super::client(), "llama.cpp Georgi Gerganov", 3)
            .await
            .unwrap();
        assert!(!h.is_empty());
        eprintln!(
            "{:?}",
            h.iter().map(|x| (&x.title, &x.url)).collect::<Vec<_>>()
        );
    }
}
