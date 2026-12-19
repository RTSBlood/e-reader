//! Guard against personal data in the repository.
//!
//! Scans every file Git would publish (tracked, plus untracked files that are
//! not ignored, so that a check before `git add` is meaningful) and the
//! identities recorded in every commit.

use crate::util;
use anyhow::{Result, bail};
use std::path::Path;

const NOREPLY: &str = "@users.noreply.github.com";
const ALLOWED_EMAIL_DOMAINS: [&str; 2] = ["example.com", "example.org"];

pub fn run(root: &Path) -> Result<()> {
    let identity = identity_terms();
    let mut problems = Vec::new();
    let listing = util::git(
        root,
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
    )?;
    let files: Vec<&str> = listing.split('\0').filter(|f| !f.is_empty()).collect();
    for file in &files {
        scan(file, "file name", &identity, true, &mut problems);
        let Ok(bytes) = std::fs::read(root.join(file)) else {
            continue; // deleted in the work tree but still in the index
        };
        let text = String::from_utf8_lossy(&bytes);
        scan(
            file,
            &text,
            &identity,
            !is_email_exempt(file),
            &mut problems,
        );
    }
    check_commits(root, &mut problems)?;
    if problems.is_empty() {
        println!(
            "privacy: {} files and the commit history are clean",
            files.len()
        );
        return Ok(());
    }
    for problem in &problems {
        eprintln!("privacy: {problem}");
    }
    bail!("{} privacy problem(s) found", problems.len())
}

/// User name, home folder and machine name, read at run time so that they
/// are never written anywhere. On CI runners they identify nobody.
fn identity_terms() -> Vec<String> {
    if std::env::var("GITHUB_ACTIONS").is_ok_and(|v| v == "true") {
        return Vec::new();
    }
    let mut terms = Vec::new();
    for var in ["USERNAME", "USER", "LOGNAME", "COMPUTERNAME", "HOSTNAME"] {
        if let Ok(value) = std::env::var(var) {
            terms.push(value);
        }
    }
    for var in ["USERPROFILE", "HOME"] {
        if let Ok(value) = std::env::var(var) {
            terms.push(value.replace('\\', "/"));
            terms.push(value.replace('/', "\\"));
        }
    }
    terms.retain(|t| t.trim().len() >= 3);
    terms.iter_mut().for_each(|t| *t = t.to_lowercase());
    terms.sort();
    terms.dedup();
    terms
}

fn is_email_exempt(file: &str) -> bool {
    let name = file.rsplit('/').next().unwrap_or(file);
    name.starts_with("LICENSE") || name == "OFL.txt" || name == "Cargo.lock"
}

fn scan(file: &str, text: &str, identity: &[String], emails: bool, out: &mut Vec<String>) {
    for (index, line) in text.lines().enumerate() {
        let at = |what: &str| format!("{file}:{}: {what}", index + 1);
        let lower = line.to_lowercase();
        if identity.iter().any(|term| contains_word(&lower, term)) {
            out.push(at("user, home or machine name"));
        }
        if has_user_path(line) {
            out.push(at("absolute path into a user folder"));
        }
        if emails {
            for email in find_emails(line) {
                if !is_allowed_email(&email) {
                    out.push(at(&format!("e-mail address `{email}`")));
                }
            }
        }
    }
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Case-sensitive search of `term` in `text` not glued to other word characters.
fn contains_word(text: &str, term: &str) -> bool {
    let bytes = text.as_bytes();
    text.match_indices(term).any(|(start, _)| {
        let end = start + term.len();
        let before_ok = start == 0 || !is_word_byte(bytes[start - 1]);
        let after_ok = end >= bytes.len() || !is_word_byte(bytes[end]);
        before_ok && after_ok
    })
}

/// `X:\Users\<name>`, `X:/Users/<name>`, `/home/<name>/` or `/Users/<name>/`.
fn has_user_path(line: &str) -> bool {
    let bytes = line.as_bytes();
    let lower = line.to_ascii_lowercase();
    for (start, _) in lower.match_indices("users") {
        let mut i = start;
        let mut separators = 0;
        while i > 0 && matches!(bytes[i - 1], b'\\' | b'/') {
            i -= 1;
            separators += 1;
        }
        let drive = i >= 2 && bytes[i - 1] == b':' && bytes[i - 2].is_ascii_alphabetic();
        if separators > 0 && drive && followed_by_name(bytes, start + "users".len()) {
            return true;
        }
    }
    for prefix in ["/home/", "/Users/"] {
        for (start, _) in line.match_indices(prefix) {
            let rest = &bytes[start + prefix.len()..];
            let name_len = rest.iter().take_while(|b| is_name_byte(**b)).count();
            if name_len > 0 && rest.get(name_len) == Some(&b'/') {
                return true;
            }
        }
    }
    false
}

fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')
}

fn followed_by_name(bytes: &[u8], mut i: usize) -> bool {
    let mut separators = 0;
    while i < bytes.len() && matches!(bytes[i], b'\\' | b'/') {
        i += 1;
        separators += 1;
    }
    separators > 0 && i < bytes.len() && bytes[i].is_ascii_alphanumeric()
}

fn find_emails(line: &str) -> Vec<String> {
    let bytes = line.as_bytes();
    let local = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'%' | b'+' | b'-');
    let domain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-');
    let mut found = Vec::new();
    for (at, _) in line.match_indices('@') {
        let start = bytes[..at]
            .iter()
            .rposition(|b| !local(*b))
            .map_or(0, |p| p + 1);
        let end = bytes[at + 1..]
            .iter()
            .position(|b| !domain(*b))
            .map_or(bytes.len(), |p| at + 1 + p);
        let host = line[at + 1..end].trim_end_matches('.');
        let tld = host.rsplit('.').next().unwrap_or("");
        let valid_host =
            host.contains('.') && tld.len() >= 2 && tld.bytes().all(|b| b.is_ascii_alphabetic());
        if start < at && valid_host {
            found.push(format!("{}@{host}", &line[start..at]));
        }
    }
    found
}

fn is_allowed_email(email: &str) -> bool {
    let lower = email.to_ascii_lowercase();
    let host = lower.rsplit('@').next().unwrap_or("");
    lower.ends_with(NOREPLY)
        || ALLOWED_EMAIL_DOMAINS
            .iter()
            .any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

fn check_commits(root: &Path, out: &mut Vec<String>) -> Result<()> {
    if util::git(root, &["rev-list", "--all", "--max-count=1"])?
        .trim()
        .is_empty()
    {
        return Ok(());
    }
    let log = util::git(root, &["log", "--all", "--format=%h%x09%ae%x09%ce"])?;
    for line in log.lines() {
        let mut fields = line.split('\t');
        let (Some(hash), Some(author), Some(committer)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        for (role, email) in [("author", author), ("committer", committer)] {
            if !email.to_ascii_lowercase().ends_with(NOREPLY) {
                out.push(format!(
                    "commit {hash}: {role} address is not a GitHub noreply address"
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // The samples are assembled at run time so that this file passes the check.

    #[test]
    fn detects_user_paths() {
        assert!(has_user_path(&["C:", "Users", "someone", "x"].join("\\")));
        assert!(has_user_path(&["\"D:", "Users", "someone\""].join("\\\\")));
        assert!(has_user_path(&["c:", "users", "someone"].join("/")));
        assert!(has_user_path(&["", "home", "someone", ".cargo"].join("/")));
        assert!(has_user_path(&["", "Users", "someone", "x"].join("/")));
        assert!(!has_user_path("/home/"));
        assert!(!has_user_path("the users of this app"));
        assert!(!has_user_path("~/.cargo and $HOME/.cargo"));
    }

    #[test]
    fn detects_emails() {
        let at = '@';
        let line = format!("mail me: a.b{at}mail.net.");
        assert_eq!(find_emails(&line), vec![format!("a.b{at}mail.net")]);
        assert!(find_emails("text: @tr(\"x\")").is_empty());
        assert!(find_emails("uses: actions/checkout@v5").is_empty());
        assert!(find_emails("dtolnay/rust-toolchain@1.100.1").is_empty());
        assert!(is_allowed_email("1+x@users.noreply.github.com"));
        assert!(is_allowed_email("someone@example.org"));
        assert!(!is_allowed_email(&format!(
            "someone{at}example.org.evil.net"
        )));
    }

    #[test]
    fn matches_whole_words_only() {
        assert!(contains_word("path of bob here", "bob"));
        assert!(!contains_word("bobsleigh", "bob"));
    }
}
