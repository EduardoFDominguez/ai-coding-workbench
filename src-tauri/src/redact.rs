//! Secret redaction for anything written to logs, events, the DB or disk.

use regex::Regex;
use std::sync::OnceLock;

fn patterns() -> &'static [Regex] {
    static P: OnceLock<Vec<Regex>> = OnceLock::new();
    P.get_or_init(|| {
        [
            r"(?i)(bearer\s+)[A-Za-z0-9._~+/=\-]{6,}",
            r"(?i)((?:[a-z_-]*key|authorization|token|secret|password)\s*[:=]\s*)[^\s,;]{6,}",
            r"\bsk-[A-Za-z0-9_\-]{8,}",
        ]
        .iter()
        .map(|p| Regex::new(p).unwrap())
        .collect()
    })
}

/// Remove known secrets verbatim, then anything that looks like a credential.
pub fn redact(text: &str, secrets: &[&str]) -> String {
    let mut out = text.to_string();
    for s in secrets.iter().filter(|s| s.len() >= 4) {
        out = out.replace(*s, "[REDACTED]");
    }
    for re in patterns() {
        out = re
            .replace_all(&out, |c: &regex::Captures| match c.get(1) {
                Some(prefix) => format!("{}[REDACTED]", prefix.as_str()),
                None => "[REDACTED]".to_string(),
            })
            .into_owned();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::redact;

    #[test]
    fn redacts_known_and_pattern_secrets() {
        let s = redact("key=hunter2secret Authorization: Bearer abc.def-ghi sk-1234567890abcd and mykey99", &["mykey99"]);
        assert!(!s.contains("hunter2secret"), "{s}");
        assert!(!s.contains("abc.def-ghi"), "{s}");
        assert!(!s.contains("sk-1234567890abcd"), "{s}");
        assert!(!s.contains("mykey99"), "{s}");
        assert_eq!(redact("nothing here", &[]), "nothing here");
    }
}
