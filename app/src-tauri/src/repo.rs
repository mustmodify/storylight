//! Where the project lives on the web (#1089, #1090): ONE constant, so JW's going-public answer changes one line. While [`REPO`] is empty every address
//! below is `None`: the problem report offers no new-issue button and the update check makes no request at all.

/// The repository as `owner/name` (a GitHub repository). Empty until the going-public decision names it.
pub const REPO: &str = "";

fn when_set(repo: &str, f: impl FnOnce(&str) -> String) -> Option<String> {
    let r = repo.trim().trim_matches('/');
    (!r.is_empty() && r.split('/').count() == 2 && r.split('/').all(|p| !p.is_empty())).then(|| f(r))
}

/// The page that opens a new issue.
pub fn issues_new_url_for(repo: &str) -> Option<String> {
    when_set(repo, |r| format!("https://github.com/{r}/issues/new"))
}

/// The public API address of the repository's latest (non-draft, non-pre-release) release.
pub fn latest_release_api_for(repo: &str) -> Option<String> {
    when_set(repo, |r| format!("https://api.github.com/repos/{r}/releases/latest"))
}

/// The start of every release page address of the repository: a release's `html_url` must begin with it to be believed.
pub fn releases_prefix_for(repo: &str) -> Option<String> {
    when_set(repo, |r| format!("https://github.com/{r}/releases/"))
}

pub fn issues_new_url() -> Option<String> {
    issues_new_url_for(REPO)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shipped_repository_is_empty_so_no_address_exists_yet() {
        assert_eq!(REPO, "", "JW's going-public answer sets this one line");
        assert!(issues_new_url().is_none() && latest_release_api_for(REPO).is_none() && releases_prefix_for(REPO).is_none());
    }

    #[test]
    fn an_owner_and_name_make_the_three_addresses_and_anything_else_makes_none() {
        assert_eq!(issues_new_url_for("o/n").as_deref(), Some("https://github.com/o/n/issues/new"));
        assert_eq!(latest_release_api_for("/o/n/").as_deref(), Some("https://api.github.com/repos/o/n/releases/latest"));
        assert_eq!(releases_prefix_for("o/n").as_deref(), Some("https://github.com/o/n/releases/"));
        for bad in ["", " ", "o", "o/", "/n", "a/b/c"] {
            assert!(issues_new_url_for(bad).is_none(), "{bad:?}");
        }
    }
}
