//! Stamps the git commit for crash logs and bug reports, the way the CLI does for `--version`.

#[path = "../veecut/build.rs"]
mod stamp;

fn main() {
    stamp::main();
}
