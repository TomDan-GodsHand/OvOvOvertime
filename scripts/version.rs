//! Dependency-free build version rules; also testable with rustc --test.
use std::{path::Path, process::Command};

#[derive(Debug, PartialEq, Eq)]
pub struct Tag {
    pub text: String,
    pub numbers: [u16; 3],
    pub prerelease: bool,
}

pub fn parse_tag(value: &str) -> Option<Tag> {
    let version = value.strip_prefix('v')?;
    let (core, pre) = match version.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (version, None),
    };
    let parts: Vec<_> = core.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let mut numbers = [0; 3];
    for (index, part) in parts.iter().enumerate() {
        if part.is_empty()
            || !part.bytes().all(|c| c.is_ascii_digit())
            || (part.len() > 1 && part.starts_with('0'))
        {
            return None;
        }
        numbers[index] = part.parse().ok()?;
    }
    if let Some(pre) = pre {
        for part in pre.split('.') {
            if part.is_empty()
                || !part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
                || (part.len() > 1
                    && part.starts_with('0')
                    && part.bytes().all(|c| c.is_ascii_digit()))
            {
                return None;
            }
        }
    }
    Some(Tag {
        text: value.to_owned(),
        numbers,
        prerelease: pre.is_some(),
    })
}

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

pub fn resolve(
    root: &Path,
    strict: bool,
    expected: Option<&str>,
    development: bool,
) -> Result<String, String> {
    if development && (strict || expected.is_some()) {
        return Err("development mode cannot be combined with an exact release tag".into());
    }
    let hash = git(root, &["rev-parse", "--short=12", "HEAD"]);
    let Some(hash) = hash else {
        if strict || expected.is_some() {
            return Err("release requires Git metadata and a committed HEAD".into());
        }
        println!("cargo:warning=Git unavailable: explicit development archive fallback 0.1.0-dev.archive");
        return Ok("0.1.0-dev.archive".into());
    };
    let status = git(root, &["status", "--porcelain", "--untracked-files=normal"])
        .ok_or("cannot check Git worktree cleanliness")?;
    let tags = git(root, &["tag", "--points-at", "HEAD"]).ok_or("cannot inspect Git tags")?;
    choose_build_version(
        &hash,
        !status.is_empty(),
        &tags,
        strict,
        expected,
        development,
    )
}

pub fn choose_build_version(
    hash: &str,
    dirty: bool,
    tags: &str,
    strict: bool,
    expected: Option<&str>,
    development: bool,
) -> Result<String, String> {
    if development {
        if strict || expected.is_some() {
            return Err("development mode cannot be combined with an exact release tag".into());
        }
        return Ok(format!(
            "0.1.0-dev.g{hash}{}",
            if dirty { ".dirty" } else { "" }
        ));
    }
    choose_version(hash, dirty, tags, strict, expected)
}

pub fn choose_version(
    hash: &str,
    dirty: bool,
    tags: &str,
    strict: bool,
    expected: Option<&str>,
) -> Result<String, String> {
    let mut valid: Vec<_> = tags.lines().filter_map(parse_tag).collect();
    if let Some(expected) = expected {
        if parse_tag(expected).is_none() {
            return Err("release tag must be canonical vMAJOR.MINOR.PATCH[-prerelease], components <= 65535".into());
        }
        valid.retain(|tag| tag.text == expected);
        if valid.is_empty() {
            return Err("requested release tag does not point at HEAD".into());
        }
    }
    if strict && dirty {
        return Err("release requires a clean worktree (including untracked files)".into());
    }
    if valid.len() > 1 {
        return Err("multiple version tags point at HEAD; specify OVOV_RELEASE_TAG".into());
    }
    if !dirty {
        if let Some(tag) = valid.first() {
            return Ok(tag.text.clone());
        }
    }
    if strict {
        return Err("release requires an exact canonical Git version tag".into());
    }
    Ok(format!(
        "0.1.0-dev.g{hash}{}",
        if dirty { ".dirty" } else { "" }
    ))
}

pub fn watch_git(root: &Path) {
    for name in ["HEAD", "index", "refs/tags", "packed-refs"] {
        if let Some(path) = git(root, &["rev-parse", "--git-path", name]) {
            let path = root.join(path);
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
    if let Some(reference) = git(root, &["symbolic-ref", "-q", "HEAD"]) {
        if let Some(path) = git(root, &["rev-parse", "--git-path", &reference]) {
            println!("cargo:rerun-if-changed={}", root.join(path).display());
        }
    }
    if let Some(files) = git(root, &["ls-files"]) {
        for file in files.lines() {
            println!("cargo:rerun-if-changed={file}");
        }
    }
    // Include new source files before their first commit.
    for path in ["src", "scripts", ".github/workflows"] {
        println!("cargo:rerun-if-changed={path}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn branch_builds_stay_development_even_at_tagged_head() {
        assert_eq!(
            choose_build_version("abcdef", false, "v1.2.3", false, None, true).unwrap(),
            "0.1.0-dev.gabcdef"
        );
        assert_eq!(
            choose_build_version("abcdef", true, "v1.2.3", false, None, true).unwrap(),
            "0.1.0-dev.gabcdef.dirty"
        );
        assert!(choose_build_version("abcdef", false, "v1.2.3", true, None, true).is_err());
        assert!(
            choose_build_version("abcdef", false, "v1.2.3", false, Some("v1.2.3"), true).is_err()
        );
    }
    #[test]
    fn accepts_canonical_windows_versions() {
        for tag in [
            "v0.0.0",
            "v1.2.3",
            "v65535.2.3",
            "v1.2.3-rc.1",
            "v1.2.3-0",
            "v1.2.3-01a",
        ] {
            assert!(parse_tag(tag).is_some(), "{tag}");
        }
    }
    #[test]
    fn rejects_noncanonical_or_unrepresentable_versions() {
        for tag in [
            "1.2.3",
            "v01.2.3",
            "v1.2",
            "v1.2.3.4",
            "v65536.0.0",
            "v1.2.3-",
            "v1.2.3-rc..1",
            "v1.2.3-01",
            "v1.2.3+build",
            "v1.2.3
",
            "v1.2.3-中文",
        ] {
            assert!(parse_tag(tag).is_none(), "{tag}");
        }
    }
    #[test]
    fn release_requires_exact_clean_tag() {
        assert_eq!(
            choose_version("abcdef", false, "v1.2.3", true, Some("v1.2.3")).unwrap(),
            "v1.2.3"
        );
        assert!(choose_version("abcdef", true, "v1.2.3", true, None).is_err());
        assert!(choose_version("abcdef", false, "", true, None).is_err());
        assert!(choose_version("abcdef", false, "v1.2.3", true, Some("v1.2.4")).is_err());
    }
    #[test]
    fn development_builds_never_invent_stable_versions() {
        assert_eq!(
            choose_version("abcdef", false, "", false, None).unwrap(),
            "0.1.0-dev.gabcdef"
        );
        assert_eq!(
            choose_version("abcdef", true, "v1.2.3", false, None).unwrap(),
            "0.1.0-dev.gabcdef.dirty"
        );
        assert!(choose_version(
            "abcdef",
            false,
            "v1.2.3
v2.0.0",
            false,
            None
        )
        .is_err());
        assert_eq!(
            choose_version(
                "abcdef",
                false,
                "v1.2.3
v2.0.0",
                true,
                Some("v2.0.0")
            )
            .unwrap(),
            "v2.0.0"
        );
    }
}
