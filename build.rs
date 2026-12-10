use std::path::Path;

// The console bundle is embedded with include_str!, so web/dist must exist before
// the crate compiles. Fail with the exact command instead of an include_str! error.
fn main() {
    let dist = Path::new(env!("CARGO_MANIFEST_DIR")).join("web/dist");
    let required = ["index.html", "assets/app.js", "assets/app.css"];
    let missing: Vec<&str> = required
        .iter()
        .copied()
        .filter(|file| !dist.join(file).is_file())
        .collect();
    if !missing.is_empty() {
        panic!(
            "web/dist is missing {} — build the console first:\n  npm --prefix web ci\n  npm --prefix web run build",
            missing.join(", ")
        );
    }
    println!("cargo:rerun-if-changed=web/dist/index.html");
    println!("cargo:rerun-if-changed=web/dist/assets/app.js");
    println!("cargo:rerun-if-changed=web/dist/assets/app.css");
}
