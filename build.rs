use std::env;
use std::process::Command;

fn main() {
    // Keep the CLI self-contained. Node is only used when building the browser assets.
    println!("cargo::rerun-if-changed=scripts/compile-space.mts");
    let mut node = Command::new("node");
    node.args(["--experimental-strip-types", "scripts/compile-space.mts"])
        .arg(env::var_os("OUT_DIR").unwrap());
    for name in [
        "map",
        "galaxy",
        "similarity",
        "design",
        "quality",
        "insights",
        "workbench",
    ] {
        let path = format!("src/space/{name}.ts");
        println!("cargo::rerun-if-changed={path}");
        node.arg(path);
    }
    let status = node
        .status()
        .expect("Building Pion Space requires Node.js 22.13+");
    assert!(
        status.success(),
        "Could not build Pion Space. Check the TypeScript diagnostics and Node.js version (22.13+)."
    );
}
