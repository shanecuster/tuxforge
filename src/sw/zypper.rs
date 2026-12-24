//! openSUSE and SUSE.
//!
//! - **Packages:** names, versions and sizes from the rpm database, repos from
//!   `zypper packages`, and which are dependencies from `/var/lib/zypp/AutoInstalled`.
//! - **Updates:** see [`check`].
//! - **History:** zypper's log is only readable by root, so [`super::rpm::history`] stands in.

use std::collections::{HashMap, HashSet};

use super::manager::{self, Package};
use super::rpm;
use crate::updates::{Outcome, Update, run};

/// Every installed package. `--no-refresh` keeps zypper off the network.
pub fn installed() -> Option<Vec<Package>> {
    let args = ["-n", "-q", "--no-refresh", "packages", "--installed-only"];
    let repos = run("zypper", &args)
        .map(|(_, out, _)| parse_repos(&out))
        .unwrap_or_default();
    let auto = std::fs::read_to_string("/var/lib/zypp/AutoInstalled").unwrap_or_default();
    let auto = parse_auto(&auto);
    Some(
        rpm::all()?
            .into_iter()
            .map(|r| Package {
                explicit: !auto.contains(r.package.name.as_str()),
                repo: repos.get(&r.package.name).cloned(),
                ..r.package
            })
            .collect(),
    )
}

/// The names in `AutoInstalled`, one per line after `#` comments.
fn parse_auto(text: &str) -> HashSet<&str> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect()
}

/// The rows of a zypper table ("i+ | repo-oss | vim | 9.2-1 | x86_64"), without its heading.
fn rows(text: &str) -> impl Iterator<Item = Vec<&str>> {
    text.lines()
        .skip_while(|l| !l.starts_with("--"))
        .skip(1)
        .map(|l| l.split('|').map(str::trim).collect())
}

/// The repo of each package. A version no repo has is listed under "@System"; when a repo
/// has another version, that is a row of its own, so such a package isn't foreign.
fn parse_repos(text: &str) -> HashMap<String, String> {
    rows(text)
        .filter_map(|row| match row[..] {
            [_, repo, name, ..] if repo != "@System" => Some((name.into(), repo.into())),
            _ => None,
        })
        .collect()
}

/// `zypper packages --unneeded`: dependencies nothing needs.
pub fn orphans() -> Option<Vec<String>> {
    let args = ["-n", "-q", "--no-refresh", "packages", "--unneeded"];
    let (code, out, _) = run("zypper", &args)?;
    (code == Some(0)).then(|| parse_unneeded(&out))
}

/// The installed packages in an `--unneeded` table, each once.
fn parse_unneeded(text: &str) -> Vec<String> {
    let mut names: Vec<String> = rows(text)
        .filter_map(|row| match row[..] {
            [state, _, name, ..] if state.starts_with('i') => Some(name.to_string()),
            _ => None,
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

/// `zypper list-updates` with its own package lists in `~/.cache/tuxforge/zypper`, which it
/// refreshes itself. The system's lists aren't touched.
///
/// zypper exits 0 even when it can't reach a repo, and lists updates from whatever it has.
/// Its messages are what tell, so [`failure`] reads them.
pub fn check() -> Outcome {
    let dir = match manager::private_lists("zypper") {
        Ok(dir) => dir.to_string_lossy().into_owned(),
        Err(e) => return Outcome::Failed(format!("can't write the package lists: {e}")),
    };
    let args = ["-n", "--xmlout", "--cache-dir", &dir, "list-updates"];
    let Some((code, out, _)) = run("zypper", &args) else {
        return Outcome::Unavailable("needs zypper".into());
    };
    if let Some(why) = failure(&out) {
        return Outcome::Failed(why);
    }
    match code {
        // 100 to 103 report on what was found; they aren't errors.
        Some(0 | 100..=103) => Outcome::Updates(parse_updates(&out)),
        _ => Outcome::Failed("zypper list-updates failed".into()),
    }
}

/// Why a check can't be trusted: an error, or a repo that is still out of date after zypper
/// tried to refresh it.
fn failure(xml: &str) -> Option<String> {
    xml.split("<message type=\"").skip(1).find_map(|m| {
        let (kind, rest) = m.split_once("\">")?;
        let words: Vec<&str> = rest
            .split("</message>")
            .next()?
            .split_whitespace()
            .collect();
        let text = unescape(&words.join(" "));
        if let Some((repo, _)) = text
            .strip_prefix("Note: Repository ")
            .and_then(|t| t.split_once(" is out-of-date"))
        {
            return Some(format!("couldn't refresh {repo}"));
        }
        // The first part says what went wrong; the rest is a log of every attempt.
        (kind == "error").then(|| text.split(" History:").next().unwrap_or(&text).to_string())
    })
}

/// Parses `<update kind="package" name=".." edition=".." edition-old=".." ...>` elements.
fn parse_updates(xml: &str) -> Vec<Update> {
    xml.split("<update ")
        .skip(1)
        .filter_map(|element| {
            let tag = element.split('>').next()?;
            let value = |key: &str| {
                let (_, rest) = tag.split_once(&format!("{key}=\""))?;
                Some(unescape(rest.split('"').next()?))
            };
            (value("kind")? == "package").then_some(())?;
            Some(Update {
                // With the space, so it can't match the end of another attribute.
                name: value(" name")?,
                old: value(" edition-old"),
                new: value(" edition")?,
            })
        })
        .collect()
}

/// Replaces XML's five escapes.
fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &str = "\
S  | Repository | Name | Version | Arch
---+------------+------+---------+-------
i+ | Main (OSS) | bash | 5.3-1   | x86_64
i+ | @System    | less | 710-1.1 | x86_64
v  | Main (OSS) | less | 710-2.1 | x86_64
i  | @System    | mine | 1-1     | noarch
";

    #[test]
    fn repos_and_unneeded_packages() {
        let repos = parse_repos(TABLE);
        assert_eq!(repos["bash"], "Main (OSS)");
        assert_eq!(repos["less"], "Main (OSS)");
        assert!(!repos.contains_key("mine"));
        assert_eq!(parse_unneeded(TABLE), ["bash", "less", "mine"]);
        assert!(parse_unneeded("No packages found.\n").is_empty());
        assert!(parse_auto("# AutoInstalled generated\n#\nlibjq1\n").contains("libjq1"));
    }

    #[test]
    fn updates_from_xml() {
        let list = parse_updates(
            "<update-status version=\"0.6\">\n<update-list>\n\
             <update kind=\"package\" name=\"less\" edition=\"710-2.1\" arch=\"x86_64\" \
             edition-old=\"710-1.1\"><summary>A &amp; B</summary></update>\
             <update kind=\"patch\" name=\"p\" edition=\"1\"/></update-list>",
        );
        assert_eq!(
            list,
            [Update {
                name: "less".into(),
                old: Some("710-1.1".into()),
                new: "710-2.1".into(),
            }]
        );
    }

    #[test]
    fn an_unreachable_repo_is_a_failure() {
        // Nothing cached yet.
        let error = "<message type=\"info\">Loading repository data...</message>\n\
             <message type=\"error\">Error building the cache:\n[repo-oss|http://x/] Failed to \
             retrieve new repository metadata.\nHistory:\n - lots more\n</message>";
        assert_eq!(
            failure(error).unwrap(),
            "Error building the cache: [repo-oss|http://x/] Failed to retrieve new repository metadata."
        );
        // An old copy that couldn't be refreshed: only a note, wrapped at any word.
        let stale = "<message type=\"info\">    Note: Repository &apos;Main&apos; is\n    \
             out-of-date. You can run &apos;zypper refresh&apos; as root.</message>";
        assert_eq!(failure(stale).unwrap(), "couldn't refresh 'Main'");
        let fine = "<message type=\"info\">Reading installed packages...</message>";
        assert_eq!(failure(fine), None);
    }
}
