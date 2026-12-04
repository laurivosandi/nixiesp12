fn main() {
    // The build ID names the whole firmware, so any crate's source change refreshes it.
    for path in [
        "src",
        "../web",
        "../display-core/src",
        "../clock-c3/src",
        "../clock-host/src",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    let revision = std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_else(|| "unknown".into());
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    println!("cargo:rustc-env=NIXIE_BUILD_ID={revision}-{time}");
}
