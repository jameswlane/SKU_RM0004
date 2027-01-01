//! Embeds the commit that CI is building, so `pirack --version` identifies it.

fn main() {
    println!("cargo::rerun-if-env-changed=GITHUB_SHA");
    let commit = std::env::var("GITHUB_SHA").unwrap_or_default();
    let commit = commit.get(..7).unwrap_or("local");
    println!("cargo::rustc-env=PIRACK_COMMIT={commit}");
}
