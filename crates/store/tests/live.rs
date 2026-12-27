//! Asks real servers, to see that they still answer as expected:
//! `cargo test -p remex-store --test live -- --ignored`

use remex_store::link::{Link, archives, commit_of, is_whole_commit};
use remex_store::package::Source;
use remex_store::{Get, download, find, get_commit};
use std::sync::Arc;

/// Finds something, downloads it, and returns the commit and the files.
fn try_link(text: &str) -> (String, usize) {
    let get: Get = Arc::new(download);
    let link = Link::parse(text).unwrap();
    let found = find(&get, &link).unwrap_or_else(|e| panic!("{text}: {e}"));
    let (package, source) = get_commit(&get, &link.repo, found).unwrap_or_else(|e| panic!("{text}: {e}"));
    let Source::Repo { commit, .. } = source else { unreachable!() };
    assert!(is_whole_commit(&commit), "{text}: {commit}");
    println!("{text}: {} {commit}, {} files", package.name, package.files.len());
    (commit, package.files.len())
}

#[test]
#[ignore = "needs a network"]
fn github() {
    let all = try_link("https://github.com/BohaLash/remex/tree/v0.1.0/packages/core").1;
    let (tag, some) = try_link("https://github.com/BohaLash/remex/tree/v0.1.0/packages/core/CSV");
    assert!(some < all);
    let short = format!("https://github.com/BohaLash/remex/commit/{}#{}", &tag[..9], &tag[..9]);
    assert_eq!(try_link(&short).0, tag);
}

/// Finds something that is no package, and downloads its archive.
fn try_archive(text: &str) {
    let get: Get = Arc::new(download);
    let link = Link::parse(text).unwrap();
    let commit = find(&get, &link).unwrap_or_else(|e| panic!("{text}: {e}")).commit;
    let archive = get(&archives(&link.repo, &commit)[0]).unwrap_or_else(|e| panic!("{text}: {e}"));
    println!("{text}: {commit}, {} bytes", archive.len());
    assert_eq!(commit_of(&archive), Some(commit), "{text}");
}

#[test]
#[ignore = "needs a network"]
fn gitlab() {
    try_archive("https://gitlab.com/gitlab-org/api/client-go/-/tree/main");
}

#[test]
#[ignore = "needs a network"]
fn bitbucket() {
    try_archive("https://bitbucket.org/atlassian/aui/src/master/");
}

#[test]
#[ignore = "needs a network"]
fn codeberg() {
    try_archive("https://codeberg.org/forgejo/docs");
}
