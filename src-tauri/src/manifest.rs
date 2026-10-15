//! Draft output protocol: the JSON manifest a model must return, plus tolerant
//! extraction and strict validation. Model output is untrusted input.

use crate::fsguard::{self, Limits};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub project: ProjectMeta,
    /// Every path the model intends to create; used to detect missing files.
    #[serde(default, deserialize_with = "string_list")]
    pub file_plan: Vec<String>,
    #[serde(default)]
    pub files: Vec<FileEntry>,
    #[serde(default, deserialize_with = "string_list")]
    pub dependencies: Vec<String>,
    #[serde(default, deserialize_with = "string_list")]
    pub setup_instructions: Vec<String>,
    #[serde(default, deserialize_with = "string_list")]
    pub test_instructions: Vec<String>,
    #[serde(default, deserialize_with = "string_list")]
    pub test_commands: Vec<String>,
    #[serde(default, deserialize_with = "string_list")]
    pub assumptions: Vec<String>,
    #[serde(default, deserialize_with = "string_list")]
    pub known_limitations: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectMeta {
    pub name: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub architecture: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntry {
    pub path: String,
    pub content: String,
}

/// Accept strings or arbitrary JSON values in list fields (models vary); never fail on shape.
fn string_list<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let v = Option::<Vec<serde_json::Value>>::deserialize(d)?.unwrap_or_default();
    Ok(v.into_iter()
        .map(|x| match x {
            serde_json::Value::String(s) => s,
            other => other.to_string(),
        })
        .collect())
}

/// Find the JSON object in a model reply: a ```json fence if present, else the
/// outermost {...} span.
pub fn extract_json(text: &str) -> Option<&str> {
    if let Some(start) = text.find("```json") {
        let rest = &text[start + 7..];
        if let Some(end) = rest.rfind("```") {
            return Some(rest[..end].trim());
        }
    }
    let s = text.find('{')?;
    let e = text.rfind('}')?;
    (e > s).then(|| &text[s..=e])
}

pub fn parse(text: &str) -> Result<Manifest, String> {
    let json = extract_json(text).ok_or("no JSON object found in model response")?;
    serde_json::from_str::<Manifest>(json).map_err(|e| format!("manifest JSON invalid: {e}"))
}

/// Paths in `file_plan` that have no file entry.
pub fn missing_files(m: &Manifest) -> Vec<String> {
    let have: HashSet<String> = m.files.iter().map(|f| norm(&f.path)).collect();
    m.file_plan.iter().filter(|p| !have.contains(&norm(p))).cloned().collect()
}

fn norm(p: &str) -> String {
    p.trim().replace('\\', "/").to_lowercase()
}

/// Add files from a continuation reply that are not already present.
pub fn merge_files(base: &mut Manifest, extra: Manifest) {
    let have: HashSet<String> = base.files.iter().map(|f| norm(&f.path)).collect();
    base.files.extend(extra.files.into_iter().filter(|f| !have.contains(&norm(&f.path))));
}

/// All validation errors; an empty vec means the manifest is safe to write.
pub fn validate(m: &Manifest, limits: &Limits) -> Vec<String> {
    let mut errs = Vec::new();
    if m.project.name.trim().is_empty() {
        errs.push("project.name is empty".into());
    }
    if m.files.is_empty() {
        errs.push("manifest contains no files".into());
    }
    let mut seen = HashSet::new();
    for f in &m.files {
        match fsguard::validate_rel_path(&f.path) {
            Ok(p) => {
                if !seen.insert(p.to_lowercase()) {
                    errs.push(format!("duplicate path (case-insensitive): {}", f.path));
                }
            }
            Err(e) => errs.push(e.to_string()),
        }
    }
    let pairs: Vec<(String, String)> = m.files.iter().map(|f| (f.path.clone(), f.content.clone())).collect();
    if let Err(e) = fsguard::check_limits(&pairs, limits) {
        errs.push(e.to_string());
    }
    for p in missing_files(m) {
        errs.push(format!("planned file missing from output: {p}"));
    }
    errs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsguard::DEFAULT_LIMITS;

    const GOOD: &str = r#"Here you go:
```json
{"project":{"name":"demo","summary":"s"},"file_plan":["a.txt","src/b.py"],
 "files":[{"path":"a.txt","content":"hi"},{"path":"src/b.py","content":"print(1)"}],
 "dependencies":["python>=3.10", {"name":"pytest"}], "test_commands":["pytest"]}
```"#;

    #[test]
    fn parses_fenced_json_and_lenient_lists() {
        let m = parse(GOOD).unwrap();
        assert_eq!(m.files.len(), 2);
        assert_eq!(m.dependencies[1], r#"{"name":"pytest"}"#);
        assert!(validate(&m, &DEFAULT_LIMITS).is_empty());
    }

    #[test]
    fn parses_bare_json() {
        let m = parse(r#"{"project":{"name":"x"},"files":[{"path":"f","content":""}]}"#).unwrap();
        assert_eq!(m.project.name, "x");
    }

    #[test]
    fn malformed_is_rejected() {
        assert!(parse("sorry, I can't do that").is_err());
        assert!(parse(r#"{"project":{"name":"x"},"files":[{"path":"f"}]}"#).is_err()); // missing content
        assert!(parse(r#"{"project": {"name": "x"}, "files": [ {"path":"a","content":"tru"#).is_err()); // truncated
    }

    #[test]
    fn unsafe_and_incomplete_manifests_fail_validation() {
        let m = parse(r#"{"project":{"name":"x"},"file_plan":["a","b"],
            "files":[{"path":"../x","content":""},{"path":"a","content":""},{"path":"A","content":""}]}"#).unwrap();
        let errs = validate(&m, &DEFAULT_LIMITS);
        assert!(errs.iter().any(|e| e.contains("traversal")), "{errs:?}");
        assert!(errs.iter().any(|e| e.contains("duplicate")), "{errs:?}");
        assert!(errs.iter().any(|e| e.contains("missing")), "{errs:?}");
    }

    #[test]
    fn merge_fills_missing() {
        let mut m = parse(r#"{"project":{"name":"x"},"file_plan":["a","b"],"files":[{"path":"a","content":"1"}]}"#).unwrap();
        assert_eq!(missing_files(&m), vec!["b"]);
        let extra = parse(r#"{"project":{"name":"x"},"files":[{"path":"a","content":"dup"},{"path":"b","content":"2"}]}"#).unwrap();
        merge_files(&mut m, extra);
        assert!(missing_files(&m).is_empty());
        assert_eq!(m.files[0].content, "1");
    }
}
